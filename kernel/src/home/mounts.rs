//! Session directory bindings. Keep canonical backing paths for descriptors
//! so unbinding never redirects existing handles to a different inode.
use super::*;

fn below(path: &str, parent: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|s| s.starts_with('/'))
}

impl Tree {
    pub(super) fn pinned(&self, path: &str) -> bool {
        self.bindings
            .iter()
            .any(|(dest, src)| below(dest, path) || below(src, path))
    }
    pub fn bind(&mut self, src: &str, dest: &str) -> Result<()> {
        if !src.starts_with('/') || !dest.starts_with('/') || self.bindings.len() >= 16 {
            return Err(-22);
        }
        let src = self.walk("/", src, 1000, true)?;
        let dest = self.walk("/", dest, 1000, true)?;
        if !writable(&dest)
            || src == "/"
            || below(&dest, &src)
            || below(&src, &dest)
            || self.pinned(&dest)
            || self
                .bindings
                .iter()
                .any(|(m, s)| below(&dest, s) || below(m, &src))
        {
            return Err(-16);
        }
        let node = &self.nodes[self.lookup(&dest)?];
        if node.uid != 1000 || !self.nodes[self.lookup(&src)?].dir() || !node.dir() {
            return Err(-13);
        }
        if Arc::strong_count(&node.lease) > 1 || !self.list(&dest, 1000)?.is_empty() {
            return Err(-16);
        }
        self.bindings.push((dest, src));
        Ok(())
    }
    pub fn unbind(&mut self, dest: &str) -> Result<()> {
        let i = self
            .bindings
            .iter()
            .position(|(m, _)| m == dest)
            .ok_or(-22i64)?;
        self.bindings.remove(i);
        Ok(())
    }
    pub fn volumes(&self) -> String {
        let mut text = format!("/home  {}    /tmp  RAM", self.status());
        for (target, source) in &self.bindings {
            text.push_str(&format!("\n{target}  bind  {source}"));
        }
        text
    }
    // Snapshot a readable file into independent RAM before releasing a
    // disconnected volume. Never publish partial data or overwrite a file.
    pub fn recover(&mut self, src: &str, dest: &str) -> Result<()> {
        let src = self.walk("/", src, 1000, true)?;
        let dest = self.walk("/", dest, 1000, false)?;
        if !home(&src) || !dest.starts_with("/tmp/") {
            return Err(-22);
        }
        let size = self.stat(&src, 1000)?.4;
        self.space(false, RECORD + dest.len() + size)?;
        let data = self.bytes(&src, 1000, false)?;
        let index = self.create(&dest, FILE | 0o600, 1000)?;
        self.nodes[index].data = data;
        Ok(())
    }
    pub fn chown(&mut self, path: &str, owner: u32, group: u32, uid: u32) -> Result<()> {
        if !writable(path) {
            return Err(-30);
        }
        self.traverse(path, uid)?;
        let i = self.lookup(path)?;
        let n = &mut self.nodes[i];
        if uid != 0
            && (uid != n.uid
                || !matches!(owner, u32::MAX) && owner != uid
                || group != u32::MAX && group != uid && group != n.gid)
        {
            return Err(-1);
        }
        if owner != u32::MAX {
            n.uid = owner;
        }
        if group != u32::MAX {
            n.gid = group;
        }
        n.changed(false);
        self.dirty |= home(path);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binding_and_rescue() {
        let mut fs = Tree::new(4096);
        fs.mkdir("/tmp/disk", 0o755, 1000).unwrap();
        fs.mkdir("/home/work", 0o700, 1000).unwrap();
        let h = fs.open("/home/work/draft", 66, 0o600, 1000).unwrap();
        fs.write(&h, b"saved in memory").unwrap();
        fs.bind("/home/work", "/tmp/disk").unwrap();
        assert_eq!(
            fs.walk("/", "/tmp/disk/draft", 1000, true).unwrap(),
            "/home/work/draft"
        );
        assert_eq!(fs.walk("/", "/tmp/disk/draft", 1022, true), Err(-13));
        assert_eq!(fs.walk("/", "/tmp/disk/..", 1000, true).unwrap(), "/tmp");
        assert_eq!(fs.rename("/home/work", "/home/new", 1000), Err(-16));
        assert_eq!(fs.mount(false), Err(-16));
        assert_eq!(fs.chown("/home/work", 1022, 1022, 1000), Err(-1));
        fs.chown("/home/work", 1022, 1022, 0).unwrap();
        assert_eq!(fs.stat("/home/work", 1000).unwrap().2, 1022);
        fs.chown("/home/work", 1000, 1000, 0).unwrap();
        fs.recover("/tmp/disk/draft", "/tmp/draft").unwrap();
        assert_eq!(fs.recover("/tmp/disk/draft", "/tmp/draft"), Err(-17));
        fs.unbind("/tmp/disk").unwrap();
        assert_eq!(
            fs.bytes("/tmp/draft", 1000, false).unwrap(),
            b"saved in memory"
        );
        assert!(fs.list("/tmp/disk", 1000).unwrap().is_empty());
    }
}
