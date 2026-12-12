use super::*;

impl Node {
    pub(super) fn paths(&self) -> impl Iterator<Item = &String> {
        core::iter::once(&self.path).chain(self.aliases.iter())
    }
    pub(super) fn record_len(&self) -> usize {
        RECORD
            + self.path.len()
            + self.len()
            + 8 * (self.len() / PAGE)
            + self.aliases.iter().map(|p| p.len() + 1).sum::<usize>()
    }
    pub(super) fn metadata(&self) -> Metadata {
        (
            self.id,
            self.mode,
            self.uid,
            self.gid,
            self.len(),
            self.times,
            if self.path.is_empty() {
                0
            } else {
                1 + self.aliases.len() as u64
            },
        )
    }
    pub(super) fn changed(&mut self, data: bool) {
        self.times[2] = now();
        if data {
            self.times[1] = self.times[2];
        }
    }
}

impl Tree {
    // Resolve components in order. In particular, ".." following a link
    // belongs to the expanded target. Never skip search permissions.
    pub fn walk(&self, base: &str, path: &str, uid: u32, follow: bool) -> Result<String> {
        if path.is_empty() {
            return Err(-2);
        }
        let mut work = if path.starts_with('/') {
            String::from(path)
        } else {
            format!("{base}/{path}")
        };
        'again: for _ in 0..=40 {
            let mut out = String::from("/");
            let mut binding = None;
            let mut parts = work.split('/').filter(|s| !s.is_empty()).peekable();
            while let Some(part) = parts.next() {
                let dir = &self.nodes[self.lookup(&out)?];
                if !dir.dir() {
                    return Err(-20);
                }
                dir.check(uid, 1)?;
                if part == "." {
                    continue;
                }
                if part == ".." {
                    if let Some((dest, _)) =
                        binding.filter(|(_, src): &(&String, &String)| **src == out)
                    {
                        out = String::from(parent(dest));
                        binding = None;
                    } else {
                        out = String::from(parent(&out));
                    }
                    continue;
                }
                if part.len() > 64 || part.bytes().any(|b| b < 32) {
                    return Err(-36);
                }
                let previous = out.len();
                if previous != 1 {
                    out.push('/');
                }
                out.push_str(part);
                if out.len() > 255 {
                    return Err(-36);
                }
                if let Some((dest, src)) = self.bindings.iter().find(|(m, _)| m == &out) {
                    self.traverse(src, uid)?;
                    binding = Some((dest, src));
                    out = src.clone();
                }
                if parts.peek().is_none() && !follow {
                    break;
                }
                if let Ok(i) = self.lookup(&out) {
                    let n = &self.nodes[i];
                    if n.mode & !0o777 == SYMLINK {
                        let target = core::str::from_utf8(&n.data).map_err(|_| -5i64)?;
                        let mut expanded = if target.starts_with('/') {
                            String::from(target)
                        } else {
                            format!("{}/{target}", &out[..previous])
                        };
                        for rest in parts {
                            expanded.push('/');
                            expanded.push_str(rest);
                        }
                        if expanded.len() > 4096 {
                            return Err(-36);
                        }
                        work = expanded;
                        continue 'again;
                    }
                }
            }
            return Ok(out);
        }
        Err(-40)
    }
    pub fn symlink(&mut self, target: &str, to: &str, uid: u32) -> Result<()> {
        if target.is_empty() || target.len() > 255 || target.contains('\0') {
            return Err(-22);
        }
        if !writable(to) {
            return Err(-30);
        }
        self.space(home(to), RECORD + to.len() + target.len())?;
        let i = self.create(to, SYMLINK | 0o777, uid)?;
        self.nodes[i].data.extend_from_slice(target.as_bytes());
        Ok(())
    }
    pub fn readlink(&self, path: &str, uid: u32) -> Result<&[u8]> {
        self.traverse(path, uid)?;
        let n = &self.nodes[self.lookup(path)?];
        if n.mode & !0o777 != SYMLINK {
            return Err(-22);
        }
        Ok(&n.data)
    }
    pub fn link(&mut self, from: &str, to: &str, uid: u32) -> Result<()> {
        if !writable(from) || !writable(to) || home(from) != home(to) {
            return Err(-18);
        }
        self.traverse(from, uid)?;
        self.traverse(to, uid)?;
        let i = self.lookup(from)?;
        let n = &self.nodes[i];
        if n.mode & !0o777 != FILE || (uid != 0 && uid != n.uid) {
            return Err(-1);
        }
        if n.aliases.len() >= 63 {
            return Err(-31);
        }
        self.nodes[self.lookup(parent(to))?].check(uid, 3)?;
        if self.lookup(to).is_ok() {
            return Err(-17);
        }
        if self.entry_count() >= MAX_NODES {
            return Err(-28);
        }
        self.space(home(to), to.len() + 1)?;
        let d = self.lookup(parent(to))?;
        self.nodes[d].changed(true);
        self.nodes[i].aliases.push(to.into());
        self.nodes[i].changed(false);
        self.dirty |= home(to);
        Ok(())
    }
    pub(super) fn entry_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| writable(&n.path) || n.path.is_empty())
            .map(|n| 1 + n.aliases.len())
            .sum()
    }
    pub fn utime(&mut self, p: &str, uid: u32, times: Option<[Option<i64>; 2]>) -> Result<()> {
        if !writable(p) {
            return Err(-30);
        }
        self.traverse(p, uid)?;
        let i = self.lookup(p)?;
        let n = &mut self.nodes[i];
        if uid != 0 && uid != n.uid {
            if times.is_some() {
                return Err(-1);
            }
            n.check(uid, 2)?;
        }
        let now = now();
        for (dst, value) in n.times.iter_mut().zip(times.unwrap_or([Some(now); 2])) {
            if let Some(t) = value {
                *dst = t;
            }
        }
        n.times[2] = now;
        self.dirty |= home(p);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistent_aliases_and_timestamps_share_one_inode() {
        let mut fs = Tree::new(4096);
        fs.mkdir("/home/a", 0o755, 1000).unwrap();
        let h = fs.open("/home/file", 66, 0o600, 1000).unwrap();
        fs.write(&h, b"shared").unwrap();
        fs.link("/home/file", "/home/a/hard", 1000).unwrap();
        fs.symlink("hard", "/home/a/soft", 1000).unwrap();
        fs.rename("/home/a", "/home/b", 1000).unwrap();
        fs.utime("/home/b/hard", 1000, Some([Some(-1), Some(42)]))
            .unwrap();
        fs.sync().unwrap();
        let mut fs = Tree::load(4096).unwrap();
        let path = fs.walk("/home", "b/soft", 1000, true).unwrap();
        assert_eq!(path, "/home/b/hard");
        let meta = fs.stat(&path, 1000).unwrap();
        assert_eq!(meta, fs.stat("/home/file", 1000).unwrap());
        assert_eq!(meta.5, [-1, 42, now()]);
        assert_eq!(meta.6, 2);
        fs.remove("/home/file", false, 1000).unwrap();
        fs.sync().unwrap();
        let fs = Tree::load(4096).unwrap();
        assert_eq!(fs.stat(&path, 1000).unwrap().6, 1);
        assert_eq!(fs.bytes(&path, 1000, false).unwrap(), b"shared");
        assert_eq!(fs.bytes(&path, 1001, false), Err(-13));
    }

    #[test]
    fn link_resolution_checks_search_access_and_limits() {
        let mut fs = Tree::new(0);
        fs.mkdir("/home/hidden", 0o700, 1000).unwrap();
        fs.symlink("/home/hidden", "/tmp/dir", 1000).unwrap();
        assert_eq!(
            fs.walk("/tmp", "dir/../file", 1000, true).unwrap(),
            "/home/file"
        );
        assert_eq!(fs.walk("/tmp", "dir/../file", 1001, true), Err(-13));
        fs.symlink("loop", "/tmp/loop", 1000).unwrap();
        assert_eq!(fs.walk("/tmp", "loop", 1000, true), Err(-40));
        assert_eq!(fs.walk("/tmp", "loop", 1000, false).unwrap(), "/tmp/loop");
        fs.open("/tmp/test", 65, 0o644, 1000).unwrap();
        assert_eq!(fs.link("/tmp/test", "/tmp/guest", 1001), Err(-1));
        assert_eq!(fs.link("/tmp/test", "/home/link", 1000), Err(-18));
        assert_eq!(fs.link("/home/hidden", "/home/link", 1000), Err(-1));
    }
}
