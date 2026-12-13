//! Private home records for the bundled Gateway client. Never follow a
//! user-supplied link, overwrite another inode, or accept a user-created seed.
use super::*;

const DIR_NAME: &str = "/home/.kui-gateway";
const SEED: &str = "/home/.kui-gateway/wrap";
const VAULT: &str = "/home/.kui-gateway/vault";
pub const MAX_RECORD: usize = 32 + 12 + 4096 + 16;

impl Tree {
    fn private_dir(&self) -> Result<bool> {
        match self.stat(DIR_NAME, 0) {
            Err(-2) => Ok(false),
            Ok((_, 0o40700, 0, 0, ..)) => Ok(true),
            _ => Err(-13),
        }
    }
    pub fn gateway_record(&self) -> Result<Vec<u8>> {
        if !self.private_dir()? {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for path in [SEED, VAULT] {
            let (_, mode, uid, gid, n, _, links) = self.stat(path, 0)?;
            if (mode, uid, gid, links) != (0o100600, 0, 0, 1)
                || if path == SEED {
                    n != 32
                } else {
                    !(29..=MAX_RECORD - 32).contains(&n)
                }
            {
                return Err(-5);
            }
            out.extend(self.bytes(path, 0, false)?);
        }
        Ok(out)
    }
    pub fn gateway_store(&mut self, record: &[u8]) -> Result<()> {
        if !(61..=MAX_RECORD).contains(&record.len()) || self.private_dir()? {
            return Err(-22);
        }
        self.mkdir(DIR_NAME, 0o700, 0)?;
        let result = (|| {
            for (path, data) in [(SEED, &record[..32]), (VAULT, &record[32..])] {
                let file = self.open(path, 1 | 64 | 128, 0o600, 0)?;
                if self.write(&file, data)? != data.len() as i64 {
                    return Err(-5);
                }
            }
            self.sync()
        })();
        if result.is_err() {
            let _ = self.gateway_forget();
        }
        result
    }
    pub fn gateway_forget(&mut self) -> Result<()> {
        if self.private_dir()? {
            for path in [VAULT, SEED] {
                match self.remove(path, false, 0) {
                    Ok(()) | Err(-2) => (),
                    Err(e) => return Err(e),
                }
            }
            self.remove(DIR_NAME, true, 0)?;
        }
        self.sync()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_gateway_round_trip() {
        let mut fs = Tree::new(4096);
        let data = vec![42; MAX_RECORD];
        fs.gateway_store(&data).unwrap();
        assert!(fs.gateway_store(&data).is_err());
        let mut fs = Tree::load(4096).unwrap();
        assert_eq!(fs.gateway_record().unwrap(), data);
        for p in [SEED, VAULT] {
            assert_eq!(fs.bytes(p, 1000, false), Err(-13));
        }
        fs.gateway_forget().unwrap();
        assert!(Tree::load(4096)
            .unwrap()
            .gateway_record()
            .unwrap()
            .is_empty());
        fs.mkdir(DIR_NAME, 0o700, 1000).unwrap();
        assert_eq!(fs.gateway_store(&data), Err(-13));
    }
}
