//! Private plaintext records. The tagged home isn't encrypted. Never follow
//! links or let a user-created node become a privileged credential file.
use super::*;
use zeroize::{Zeroize, Zeroizing};

pub(super) const DIRECTORY: &str = "/home/.kui-keys";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Monid,
    Nebius,
}

impl Provider {
    fn path(self) -> &'static str {
        match self {
            Self::Monid => "/home/.kui-keys/monid",
            Self::Nebius => "/home/.kui-keys/nebius",
        }
    }

    pub fn limit(self) -> usize {
        match self {
            Self::Monid => 512,
            // Keep both files strictly inline (no paging of secret data).
            Self::Nebius => 4095,
        }
    }
}

impl Tree {
    fn key_dir(&self) -> Result<bool> {
        match self.stat(DIRECTORY, 0) {
            Err(-2) => Ok(false),
            Ok((_, 0o40700, 0, 0, ..)) => Ok(true),
            _ => Err(-13),
        }
    }

    // Borrow under the home lock. No key copy in an argv, fd or syscall log.
    pub fn provider_key(&self, provider: Provider) -> Result<Option<&[u8]>> {
        if !self.key_dir()? {
            return Ok(None);
        }
        match self.stat(provider.path(), 0) {
            Err(-2) => Ok(None),
            Ok((_, 0o100600, 0, 0, n, _, 1)) if (1..=provider.limit()).contains(&n) => {
                let node = &self.nodes[self.lookup(provider.path())?];
                if self.status() != "persistent"
                    || node.data.len() != n
                    || !node.data.iter().all(u8::is_ascii_graphic)
                {
                    return Err(-5);
                }
                Ok(Some(&node.data))
            }
            _ => Err(-13),
        }
    }

    pub fn save_provider(&mut self, provider: Provider, key: &[u8]) -> Result<()> {
        if self.status() != "persistent" {
            return Err(-19);
        }
        if !(1..=provider.limit()).contains(&key.len()) || !key.iter().all(u8::is_ascii_graphic) {
            return Err(-22);
        }
        let path = provider.path();
        let replacing = self.provider_key(provider)?.is_some();
        if !self.key_dir()? {
            self.mkdir(DIRECTORY, 0o700, 0)?;
        }
        let idx = if replacing {
            self.lookup(path)?
        } else {
            self.create(path, FILE | 0o600, 0)?
        };
        // create() can compact the node array. Keep this index only across
        // sync(), which commits the inactive snapshot without reordering.
        let mut swap = Zeroizing::new(key.to_vec());
        core::mem::swap(&mut self.nodes[idx].data, &mut *swap);
        self.nodes[idx].changed(true);
        self.dirty = true;
        if let Err(e) = self.sync() {
            core::mem::swap(&mut self.nodes[idx].data, &mut *swap);
            if !replacing {
                self.remove(path, false, 0)?;
            }
            return Err(e);
        }
        Ok(())
    }

    pub fn forget_provider(&mut self, provider: Provider) -> Result<()> {
        if self.provider_key(provider)?.is_none() {
            return Err(-2);
        }
        let idx = self.lookup(provider.path())?;
        let mut old = self.nodes.remove(idx);
        self.dirty = true;
        if let Err(e) = self.sync() {
            self.nodes.insert(idx, old);
            return Err(e);
        }
        old.data.zeroize();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Provider::*;

    #[test]
    fn private_keys_replace_and_survive_independently() {
        let mut fs = Tree::new(4096);
        for p in [Monid, Nebius] {
            fs.save_provider(p, &[65; 16]).unwrap();
            let (_, mode, uid, gid, _, _, links) = fs.stat(p.path(), 0).unwrap();
            assert_eq!((mode, uid, gid, links), (0o100600, 0, 0, 1));
            assert!(fs.bytes(p.path(), 1000, false).is_err());
        }
        assert!(fs.rename(DIRECTORY, "/home/moved", 1000).is_err());
        fs.save_provider(Monid, &[66; 12]).unwrap();
        let mut fs = Tree::load(4096).unwrap();
        assert!(fs.provider_key(Monid).unwrap().unwrap() == [66; 12]);
        assert!(fs.provider_key(Nebius).unwrap().unwrap() == [65; 16]);
        fs.forget_provider(Monid).unwrap();
        assert!(Tree::load(4096)
            .unwrap()
            .provider_key(Monid)
            .unwrap()
            .is_none());
    }

    #[test]
    fn full_home_preserves_previous_key() {
        let mut fs = Tree::new(4096);
        fs.save_provider(Monid, &[65; 16]).unwrap();
        let f = fs.open("/home/full", 1 | 64, 0o600, 1000).unwrap();
        // Force sync to return ENOSPC before it writes the inactive slot.
        let id = fs.index(&f).unwrap();
        let limit = fs.limit();
        fs.nodes[id].data.resize(limit, 0);
        assert!(fs.save_provider(Monid, &[66; 12]).is_err());
        assert!(fs.provider_key(Monid).unwrap().unwrap() == [65; 16]);
        assert!(fs.save_provider(Nebius, &[67; 12]).is_err());
        assert!(fs.provider_key(Nebius).unwrap().is_none());
    }

    #[test]
    fn refuse_untrusted_paths_invalid_keys_and_ram() {
        assert!(Tree::new(0).save_provider(Monid, &[65]).is_err());
        let mut fs = Tree::new(4096);
        for b in [&[][..], &[65, 10], &[32], &[65; 513]] {
            assert!(fs.save_provider(Monid, b).is_err());
        }
        fs.mkdir(DIRECTORY, 0o700, 1000).unwrap();
        assert!(fs.save_provider(Nebius, &[65]).is_err());
        fs.remove(DIRECTORY, true, 1000).unwrap();
        fs.mkdir(DIRECTORY, 0o700, 0).unwrap();
        fs.symlink("/home/victim", Monid.path(), 0).unwrap();
        assert!(fs.save_provider(Monid, &[65]).is_err());
        assert!(fs.provider_key(Monid).is_err());
    }
}
