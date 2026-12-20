// SPDX-License-Identifier: MIT
//! Intel 8000 extended NVM and MCC v2 request / v3 profile. Wire fields checked
//! against OpenBSD if_iwmreg.h, FreeBSD iwm_nvm_read_chunk and Intel's
//! fw/api/nvm-reg.h and iwl-nvm-parse.c (Linux v6.12, BSD option).
use super::{
    association::Band,
    firmware::{word, Result},
};
use alloc::{format, string::String, vec::Vec};

const SLOT_COUNT: usize = 51;
const VALID: u16 = 1;
const ACTIVE: u16 = 1 << 3;
const RADAR: u16 = 1 << 4;
const INDOOR: u16 = 1 << 5;
const DFS: u16 = 1 << 7;
const WIDTH_20: u16 = 1 << 8;
const CHUNK: usize = 2048;

// Extended NVM includes the intervening DFS and non-local channel slots.
// Keep their indices even when local policy omits those channels entirely.
fn channel_number(slot: usize) -> u8 {
    match slot {
        0..=13 => 1 + slot as u8,
        14..=41 => 36 + 4 * (slot as u8 - 14),
        _ => 149 + 4 * (slot as u8 - 42),
    }
}

fn half(bytes: &[u8], at: usize) -> Result<u16> {
    let b = bytes.get(at..at + 2).ok_or("short NVM or MCC field")?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

// Section offsets are byte offsets. The largest prefix (2576 bytes) needs
// 41 reads at 64 bytes per reply. Bound even a stream of tiny successes.
const MAX_READS: usize = 64;
fn section(
    exchange: &mut impl FnMut(&[u8]) -> Result<Vec<u8>>,
    log: &mut dyn FnMut(&str),
    id: u16,
    needed: usize,
) -> Result<Vec<u8>> {
    let mut data = Vec::with_capacity(needed);
    let mut reported_type = false;
    for read in 0..MAX_READS {
        let offset = data.len() as u16;
        let mut cmd = [0; 8]; // read, cache
        cmd[2..4].copy_from_slice(&id.to_le_bytes());
        cmd[4..6].copy_from_slice(&offset.to_le_bytes());
        cmd[6..8].copy_from_slice(&(CHUNK as u16).to_le_bytes());
        let reply = exchange(&cmd)?;
        if reply.len() < 8 {
            log(&format!(
                "wifi: NVM req id={id} off={offset} len={CHUNK} short header rx={}",
                reply.len()
            ));
            return Err("short NVM reply header");
        }
        let at = half(&reply, 0)?;
        let len = usize::from(half(&reply, 2)?);
        let kind = half(&reply, 4)?;
        let status = half(&reply, 6)?;
        // As in iwm_nvm_read_chunk, type is diagnostic. The sole outstanding
        // read is matched by command and Q0 slot before we see its payload.
        let invalid = len == 0 || len > CHUNK || reply.len() != 8 + len;
        if read == 0 || status != 0 || at != offset || invalid || (kind != id && !reported_type) {
            log(&format!(
                "wifi: NVM req id={id} off={offset} len={CHUNK} reply off={at} \
                 len={len} type={kind} status={status} rx={}",
                reply.len()
            ));
            reported_type |= kind != id;
        }
        // Failed reads do not carry usable offset or length fields.
        match status {
            0 => {}
            1 if offset != 0 => return Err("short mandatory NVM section"),
            _ => return Err("NVM section read refused"),
        }
        if at != offset {
            return Err("NVM reply offset mismatch");
        }
        if invalid {
            return Err("invalid NVM chunk length");
        }
        data.extend_from_slice(&reply[8..8 + len.min(needed - data.len())]);
        if data.len() == needed {
            return Ok(data);
        }
    }
    Err("NVM section read limit")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TxLimitSource {
    Board,
    BoardAndMcc,
}

#[derive(Clone, Copy, Debug)]
pub struct Channel {
    pub band: Band,
    pub number: u8,
    pub may_listen: bool,
    pub may_join: bool,
    pub ht20: bool,
    pub tx_limit_source: TxLimitSource,
}

#[derive(Clone)]
pub struct ChannelPlan {
    pub tx: u8,
    pub rx: u8,
    entries: Vec<Channel>,
    origin: String,
}

impl ChannelPlan {
    pub fn channels(&self, band: Band) -> impl Iterator<Item = u8> + '_ {
        self.entries
            .iter()
            .filter(move |c| c.band == band && c.may_listen)
            .map(|c| c.number)
    }

    pub fn get(&self, number: u16) -> Option<Channel> {
        self.entries
            .iter()
            .find(|c| u16::from(c.number) == number)
            .copied()
    }

    pub fn summary(&self) -> String {
        format!(
            "{} listen={}/{} join={}",
            self.origin,
            self.channels(Band::Low).count(),
            self.channels(Band::High).count(),
            self.entries.iter().filter(|c| c.may_join).count()
        )
    }

    #[cfg(test)]
    pub fn fixture() -> Self {
        BoardProfile {
            tx: 3,
            rx: 3,
            sku: 7,
            lar: false,
            flags: [VALID | ACTIVE | WIDTH_20; SLOT_COUNT],
        }
        .plan(None, false)
        .unwrap()
    }
}

pub struct BoardProfile {
    pub tx: u8,
    pub rx: u8,
    pub lar: bool,
    // Bits 0/1/2 enable low/high/HT. VHT (bit 3) and MIMO (disabled by
    // bit 5) never expand our single-stream HT20 policy.
    sku: u32,
    flags: [u16; SLOT_COUNT],
}

fn antenna(tlv: u32, board: u32) -> Result<u8> {
    let allowed = if board & 15 == 0 { 15 } else { board & 15 };
    let mask = (tlv & allowed) as u8;
    if mask == 0 || mask & !7 != 0 {
        return Err("invalid NVM and firmware antenna intersection");
    }
    Ok(mask)
}

pub fn mcc_request() -> [u8; 28] {
    let mut cmd = [0; 28];
    cmd[..3].copy_from_slice(&[0x5a, 0x5a, 0x10]); // GET_CURRENT, never set a country
    cmd
}

struct Region<'a> {
    words: &'a [u8],
    origin: String,
}

fn region(resp: &[u8]) -> Result<Region<'_>> {
    if word(resp, 0)? > 1 {
        return Err("MCC profile refused");
    }
    let count = word(resp, 12)? as usize;
    if !(1..=SLOT_COUNT).contains(&count) || resp.len() != 16 + count * 4 {
        return Err("invalid MCC profile length");
    }
    // Intel v6.12 mvm/nvm.c documents two encodings of the world
    // domain. Normalize only its display code. Permissions still come
    // from the validated channel words, including for the world profile.
    let cc = match half(resp, 4)? {
        0 => *b"00",
        value => value.to_be_bytes(),
    };
    let source = resp[7];
    if (!cc.iter().all(u8::is_ascii_uppercase) && cc != *b"00")
        || cc == *b"ZZ"
        || !matches!(source, 0..=5 | 7 | 9 | 0x10)
    {
        return Err("invalid MCC origin");
    }
    Ok(Region {
        words: &resp[16..],
        origin: format!(
            "MCC={}{} source={source} geo={:#x} slots={count}",
            cc[0] as char,
            cc[1] as char,
            half(resp, 10)?
        ),
    })
}

impl BoardProfile {
    pub fn read(
        phy: u32,
        log: &mut dyn FnMut(&str),
        mut exchange: impl FnMut(&[u8]) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        // FreeBSD iwm_get_nvm_version uses the full extended 8000 field.
        // Truncating to 16 bits can select the old LAR offset.
        let version = word(&section(&mut exchange, log, 1, 4)?, 0)?;
        let lar_at = 2 * if version < 0x0e39 { 0x4c7 } else { 0x507 };
        let reg = section(&mut exchange, log, 3, lar_at + 2)?;
        let board = section(&mut exchange, log, 12, 8)?;
        let radio = word(&board, 0)?;
        let mut flags = [0; SLOT_COUNT];
        for (i, item) in flags.iter_mut().enumerate() {
            *item = half(&reg, 2 * i)?;
        }
        Ok(Self {
            tx: antenna(phy >> 16, radio >> 24)?,
            rx: antenna(phy >> 20, radio >> 28)?,
            lar: half(&reg, lar_at)? & 7 != 0,
            sku: word(&board, 4)?,
            flags,
        })
    }

    pub fn plan(&self, profile: Option<&[u8]>, indoor: bool) -> Result<ChannelPlan> {
        let (region, tx_limit_source) = match (self.lar, profile) {
            (true, Some(bytes)) => (Some(region(bytes)?), TxLimitSource::BoardAndMcc),
            (true, None) => return Err("LAR requires an MCC profile"),
            (false, None) => (None, TxLimitSource::Board),
            (false, Some(_)) => return Err("unexpected MCC profile"),
        };
        let mut entries = Vec::new();
        for (i, &board) in self.flags.iter().enumerate() {
            let number = channel_number(i);
            let Some(band) = Band::for_channel(number.into()) else {
                continue;
            };
            if self.sku & (if band == Band::Low { 1 } else { 2 }) == 0 {
                continue;
            }
            let local = match &region {
                Some(r) if i * 4 >= r.words.len() => continue, // omitted slots grant nothing
                Some(r) => half(r.words, i * 4)?,
                None => board,
            };
            let permitted = board & local;
            let restricted = board | local;
            let may_listen = permitted & VALID != 0;
            // Expand passive discovery only. Never originate on 12/13,
            // even on boards that report the active bit for these slots.
            let may_join = may_listen
                && !matches!(number, 12 | 13)
                && permitted & (ACTIVE | WIDTH_20) == (ACTIVE | WIDTH_20)
                && restricted & (RADAR | DFS) == 0
                && (indoor || restricted & INDOOR == 0);
            entries.push(Channel {
                band,
                number,
                may_listen,
                may_join,
                ht20: may_join && self.sku & 4 != 0,
                tx_limit_source,
            });
        }
        if !entries.iter().any(|c| c.may_listen) {
            return Err("no permitted 8260 listen channels");
        }
        Ok(ChannelPlan {
            tx: self.tx,
            rx: self.rx,
            entries,
            origin: region.map_or_else(|| String::from("static NVM"), |r| r.origin),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const ENABLE: u16 = VALID | ACTIVE | WIDTH_20;
    fn read_board(version: u32, lar_word: usize, radio: u32, sku: u32) -> Result<BoardProfile> {
        let mut chunks = Vec::new();
        let board = BoardProfile::read(0x00330000, &mut |_| {}, |req| {
            assert_eq!(req.len(), 8);
            assert_eq!(half(req, 0)?, 0);
            assert_eq!(half(req, 6)?, 2048);
            let (id, at) = (half(req, 2)?, half(req, 4)? as usize);
            chunks.push((id, at));
            let payload = match id {
                1 => version.to_le_bytes().to_vec(),
                3 => {
                    let mut reg = vec![0; 2576];
                    reg[..102].copy_from_slice(&ENABLE.to_le_bytes().repeat(51));
                    reg[2 * lar_word] = 4;
                    reg
                }
                12 => [radio.to_le_bytes(), sku.to_le_bytes()].concat(),
                _ => panic!("unexpected section"),
            };
            let data = &payload[at..payload.len().min(at + CHUNK)];
            let mut r = vec![0; 8];
            r[..2].copy_from_slice(&req[4..6]);
            r[2..4].copy_from_slice(&(data.len() as u16).to_le_bytes());
            r[4..6].copy_from_slice(&req[2..4]);
            r.extend_from_slice(data);
            Ok(r)
        })?;
        assert_eq!(chunks, [(1, 0), (3, 0), (3, 2048), (12, 0)]);
        Ok(board)
    }

    fn mcc(count: u8) -> Vec<u8> {
        let mut p = vec![0; 16];
        p[4..6].copy_from_slice(b"BG"); // LE 'GB'
        p[7] = 7;
        p[12] = count;
        for _ in 0..count {
            p.extend_from_slice(&(0xffff0000 | ENABLE as u32).to_le_bytes());
        }
        p
    }

    #[test]
    fn extended_nvm_versions_lar_antenna_and_sku() {
        assert!(read_board(0x10000, 0x507, 0, 7).unwrap().lar);
        assert!(antenna(8, 8).is_err());
        let board = read_board(0xe38, 0x4c7, 0x21000000, 7).unwrap();
        assert!(board.lar);
        assert_eq!((board.tx, board.rx), (1, 2));
        assert!(read_board(0xe39, 0x507, 0x41000000, 7).is_err());
        assert!(read_board(0xe39, 0x507, 0x14000000, 7).is_err());
        let board = read_board(0xe39, 0x4c7, 0, 2).unwrap();
        assert!(!board.lar);
        let plan = board.plan(None, false).unwrap();
        assert_eq!((plan.tx, plan.rx), (3, 3));
        assert!(plan.channels(Band::Low).next().is_none());
        assert_eq!(
            plan.channels(Band::High).collect::<Vec<_>>(),
            Band::High.channels()
        );
        let ch = plan.get(40).unwrap();
        assert_eq!(ch.tx_limit_source, TxLimitSource::Board);
        assert!(ch.may_join && !ch.ht20);
        assert!(read_board(0xe39, 0x4c7, 0, 0)
            .unwrap()
            .plan(None, false)
            .is_err());
    }

    #[test]
    fn nvm_72_byte_sw_reply_without_section_echo() {
        let mut lines = Vec::new();
        let sw = section(
            &mut |req| {
                assert_eq!(req, [0, 0, 1, 0, 0, 0, 0, 8]);
                let mut r = vec![0; 72];
                r[2] = 64;
                r[8..12].copy_from_slice(&0xe39u32.to_le_bytes());
                Ok(r)
            },
            &mut |line| lines.push(String::from(line)),
            1,
            4,
        )
        .unwrap();
        assert_eq!(
            lines,
            ["wifi: NVM req id=1 off=0 len=2048 reply off=0 len=64 type=0 status=0 rx=72"]
        );
        assert_eq!(word(&sw, 0).unwrap(), 0xe39);
    }

    #[test]
    fn nvm_regulatory_prefix_follows_short_chunks() {
        let mut reads = 0;
        let reg = section(
            &mut |req| {
                assert_eq!(half(req, 4)?, reads * 64);
                reads += 1;
                let mut r = vec![0; 72];
                r[..2].copy_from_slice(&req[4..6]);
                r[2] = 64;
                r[4] = 3;
                Ok(r)
            },
            &mut |_| {},
            3,
            2576,
        )
        .unwrap();
        assert_eq!(reads, 41);
        assert_eq!(reg.len(), 2576);
    }

    #[test]
    fn nvm_offset_mismatch_logs_header_only_and_status_takes_precedence() {
        let mut r = vec![0; 72];
        r[0] = 32;
        r[2] = 64;
        r[4] = 1;
        r[8..].fill(0xab);
        let mut lines = Vec::new();
        let err = section(
            &mut |_| Ok(r.clone()),
            &mut |line| lines.push(String::from(line)),
            1,
            4,
        );
        assert_eq!(err, Err("NVM reply offset mismatch"));
        assert_eq!(
            lines,
            ["wifi: NVM req id=1 off=0 len=2048 reply off=32 len=64 type=1 status=0 rx=72"]
        );
        r[6] = 1;
        assert_eq!(
            section(&mut |_| Ok(r.clone()), &mut |_| {}, 1, 4),
            Err("NVM section read refused")
        );
    }

    #[test]
    fn nvm_rejects_truncated_oversized_and_nonprogressing_reads() {
        for len in [0, 7, 8, 8 + CHUNK + 1] {
            let mut r = vec![0; len];
            if len > 8 {
                r[2..4].copy_from_slice(&((CHUNK + 1) as u16).to_le_bytes());
            }
            assert!(section(&mut |_| Ok(r.clone()), &mut |_| {}, 3, 2576).is_err());
        }
        let mut calls = 0;
        let err = section(
            &mut |req| {
                calls += 1;
                Ok(vec![req[4], req[5], 1, 0, 3, 0, 0, 0, 0])
            },
            &mut |_| {},
            3,
            2576,
        );
        assert_eq!(err, Err("NVM section read limit"));
        assert_eq!(calls, MAX_READS);
    }

    #[test]
    fn nvm_refuses_wrong_reply_and_short_mandatory_section() {
        for pos in [0, 2, 6] {
            let mut r = vec![0; 12];
            r[2] = 4;
            r[4] = 1;
            r[pos] ^= 1;
            assert!(section(&mut |_| Ok(r.clone()), &mut |_| {}, 1, 4).is_err());
        }
        let result = section(
            &mut |req| {
                let mut r = vec![0; 8];
                r[..2].copy_from_slice(&req[4..6]);
                r[4] = 3;
                if half(req, 4)? == 0 {
                    r[2..4].copy_from_slice(&req[6..8]);
                    r.resize(8 + CHUNK, 0);
                } else {
                    r[6] = 1;
                }
                Ok(r)
            },
            &mut |_| {},
            3,
            2576,
        );
        assert_eq!(result, Err("short mandatory NVM section"));
    }

    #[test]
    fn mcc_requires_valid_origin_status_count_and_exact_length() {
        let req = mcc_request();
        assert_eq!(&req[..3], &[0x5a, 0x5a, 0x10]);
        assert!(req[3..].iter().all(|b| *b == 0));
        let board = read_board(0xe39, 0x507, 0, 7).unwrap();
        assert!(board.lar && board.plan(None, false).is_err());
        for bad in [
            mcc(0),
            mcc(52),
            mcc(51)[..219].to_vec(),
            mcc(51)[..15].to_vec(),
        ] {
            assert!(board.plan(Some(&bad), false).is_err());
        }
        for (at, value) in [(0, 2), (7, 8), (7, 0x11), (5, 0), (12, 16), (15, 1)] {
            let mut bad = mcc(51);
            bad[at] = value;
            assert!(board.plan(Some(&bad), false).is_err());
        }
        let mut short = mcc(16);
        short[0] = 1;
        let plan = board.plan(Some(&short), false).unwrap();
        assert!(plan.summary().contains("MCC=GB"));
        assert!(plan.get(40).unwrap().may_join);
        assert!(plan.get(44).is_none());
        assert!(plan.get(149).is_none());
    }

    #[test]
    fn zero_world_code_grants_only_explicit_firmware_channels() {
        let board = read_board(0xe39, 0x507, 0, 7).unwrap();
        let mut profile = mcc(16);
        profile[4..6].fill(0);
        profile[16 + 15 * 4] &= !(ACTIVE as u8);
        let plan = board.plan(Some(&profile), false).unwrap();
        assert!(plan.summary().contains("MCC=00"));
        assert!(!plan.get(40).unwrap().may_join);
        assert!(plan.get(149).is_none());
        profile[7] = 8;
        assert!(board.plan(Some(&profile), false).is_err());
    }

    #[test]
    fn local_and_firmware_restrictions_both_apply() {
        assert_eq!([14, 15, 42, 46].map(channel_number), [36, 40, 149, 165]);
        let mut board = read_board(0xe39, 0x507, 0, 7).unwrap();
        let mut profile = mcc(51);
        board.flags[14] &= !ACTIVE;
        board.flags[42] |= RADAR;
        board.flags[46] |= DFS;
        profile[16 + 15 * 4] |= INDOOR as u8;
        profile[16 + 16 * 4 + 1] = 0;
        profile[16 + 17 * 4] &= !(VALID as u8);
        let plan = board.plan(Some(&profile), false).unwrap();
        for number in [36, 40, 44, 149, 165] {
            let c = plan.get(number).unwrap();
            assert!(c.may_listen && !c.may_join && !c.ht20);
        }
        assert!(
            board
                .plan(Some(&profile), true)
                .unwrap()
                .get(40)
                .unwrap()
                .may_join
        );
        assert_eq!(
            plan.channels(Band::High).collect::<Vec<_>>(),
            [36, 40, 44, 149, 153, 157, 161, 165]
        );
        let frame = super::super::wrap(&super::super::high_beacon(40));
        let mut ap = super::super::association::beacon(&frame, (40, -58)).unwrap();
        assert!(ap.authorize(&plan).is_err());
        let mut survey = super::super::survey::Survey::for_network(b"test");
        survey.observe(&frame, 40, -58, 0, &plan);
        assert!(survey.result.is_none());
        assert!(survey.snapshot()[0].security == super::super::survey::Security::ListenOnly);
        // Keep both rows. Only the weaker permitted AP can win selection.
        let allowed = super::super::wrap(&super::super::high_beacon(153));
        survey.observe(&allowed, 153, -72, 0, &plan);
        survey.observe(&frame, 40, -40, 0, &plan);
        let rows = survey.snapshot();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].identity.channel, 40);
        assert_eq!(rows[1].identity.channel, 153);
        assert_eq!(survey.result.unwrap().channel, 153);
        assert!(!plan.get(48).unwrap().may_listen);
        for n in [12, 13] {
            let c = plan.get(n).unwrap();
            assert!(c.may_listen && !c.may_join && !c.ht20);
        }
        for n in [14, 52, 144, 169, 181, 257] {
            assert!(plan.get(n).is_none());
        }
        let c = plan.get(153).unwrap();
        assert!(c.may_join && c.ht20);
        assert_eq!(c.tx_limit_source, TxLimitSource::BoardAndMcc);
    }
}
