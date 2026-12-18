//! Bounded, typed output from /bin/monid. The desktop only reads these
//! snapshots. No network access or provider text in executable source.
extern crate alloc;
use alloc::{format, string::String, vec::Vec};

const MAX_ROWS: usize = 7;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Tool {
    Weather,
    Search,
    Answers,
    Issues,
}

impl Tool {
    pub fn price(self) -> u32 {
        match self {
            Self::Weather => 950,
            Self::Search | Self::Answers | Self::Issues => 150,
        }
    }

    pub fn flag(self) -> &'static str {
        match self {
            Self::Weather => "--weather",
            Self::Search => "--help-search",
            Self::Answers => "--answers",
            Self::Issues => "--issues",
        }
    }

    pub fn valid(self, input: &str) -> bool {
        if !printable(input, 96) {
            return false;
        }
        match self {
            Self::Issues => {
                let Some((owner, repo)) = input.split_once('/') else {
                    return false;
                };
                [owner, repo].iter().all(|part| {
                    part.as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                })
            }
            Self::Answers => id(input).is_some(),
            Self::Weather | Self::Search => true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub rows: Vec<Row>,
    /// None means no actual charge was reported. Never substitute the quote.
    pub charge: Option<u32>,
    pub bytes: usize,
}

#[derive(Clone, Debug)]
pub enum Row {
    Day {
        date: String,
        high: i32,
        rain: u32,
        condition: String,
    },
    Question {
        id: u32,
        score: i32,
        count: u32,
        title: String,
    },
    Answer {
        id: u32,
        score: i32,
        accepted: bool,
        body: String,
    },
    Ticket {
        number: u32,
        comments: u32,
        is_pr: bool,
        state: String,
        title: String,
    },
}

fn printable(s: &str, cap: usize) -> bool {
    s.len() <= cap && !s.trim().is_empty() && s.bytes().all(|b| (32..=126).contains(&b))
}

fn id(s: &str) -> Option<u32> {
    if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().filter(|n| *n != 0)
}

fn bit(s: &str) -> Option<bool> {
    match s {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn parse_rows(tool: Tool, lines: &str) -> Option<Vec<Row>> {
    let mut rows = Vec::new();
    for line in lines.split_terminator('\n') {
        let mut fields = line.split('\t');
        let (a, b, c, text) = (
            fields.next()?,
            fields.next()?,
            fields.next()?,
            fields.next()?,
        );
        if rows.len() == MAX_ROWS || fields.next().is_some() || !printable(text, 320) {
            return None;
        }
        rows.push(match tool {
            Tool::Weather => {
                let high = b.parse().ok()?;
                let rain = c.parse().ok()?;
                if !(-100..=100).contains(&high)
                    || rain > 100
                    || a.len() != 10
                    || !a.bytes().enumerate().all(|(i, v)| {
                        if i == 4 || i == 7 {
                            v == b'-'
                        } else {
                            v.is_ascii_digit()
                        }
                    })
                {
                    return None;
                }
                Row::Day {
                    date: a.into(),
                    high,
                    rain,
                    condition: text.into(),
                }
            }
            Tool::Search => Row::Question {
                id: id(a)?,
                score: b.parse().ok()?,
                count: c.parse().ok()?,
                title: text.into(),
            },
            Tool::Answers => Row::Answer {
                id: id(a)?,
                score: b.parse().ok()?,
                accepted: bit(c)?,
                body: text.into(),
            },
            Tool::Issues => {
                let (kind, state) = c.split_once(':')?;
                if !matches!(state, "open" | "closed") {
                    return None;
                }
                Row::Ticket {
                    number: id(a)?,
                    comments: b.parse().ok()?,
                    is_pr: match kind {
                        "pr" => true,
                        "issue" => false,
                        _ => return None,
                    },
                    state: state.into(),
                    title: text.into(),
                }
            }
        });
    }
    Some(rows)
}

pub fn parse(tool: Tool, text: &str) -> Option<Snapshot> {
    // The worker writes one complete receipt line followed by complete rows.
    // Missing trailing newlines can mean the job capture was truncated.
    if !text.ends_with('\n') {
        return None;
    }
    let (header, lines) = text.split_once('\n')?;
    let mut fields = header.split(' ');
    let billed = bit(fields.next()?)?;
    let micros: u32 = fields.next()?.parse().ok()?;
    let bytes = fields.next()?.parse().ok()?;
    if fields.next().is_some()
        || micros > tool.price()
        || (!billed && micros != tool.price())
        || !(1..=256 * 1024).contains(&bytes)
    {
        return None;
    }
    Some(Snapshot {
        rows: parse_rows(tool, lines)?,
        charge: billed.then_some(micros),
        bytes,
    })
}

pub fn sample(tool: Tool) -> Snapshot {
    let lines = match tool {
        Tool::Weather => "2026-12-18\t26\t10\tClear\n2026-12-19\t21\t70\tShowers\n2026-12-20\t23\t20\tCloudy\n",
        Tool::Search => "12\t18\t2\tWhy does C report an implicit function declaration?\n23\t6\t1\tWhere should a function prototype go?\n",
        Tool::Answers => "19\t14\t1\tDeclare the function before calling it. Include the header that declares it, then rebuild.\n21\t4\t0\tCheck the spelling of the function and the return type in its declaration.\n",
        Tool::Issues => "11\t3\tissue:open\tAlign the keyboard shortcuts in Help\n18\t1\tpr:open\tKeep the selected row visible when paging\n24\t0\tissue:open\tDocument the offline samples\n",
    };
    Snapshot {
        rows: parse_rows(tool, lines).unwrap_or_default(),
        charge: None,
        bytes: 0,
    }
}

/// Only include selected tickets. Escape Markdown syntax in the title so a
/// post cannot add a link, image or HTML tag to the saved checklist.
pub fn worklist(repo: &str, rows: &[Row], selected: u8) -> Option<String> {
    if !Tool::Issues.valid(repo)
        || rows.len() > MAX_ROWS
        || selected == 0
        || selected >> rows.len() != 0
    {
        return None;
    }
    let mut md = format!("# Worklist for `{repo}`\n\n");
    for (i, row) in rows.iter().enumerate() {
        if selected & (1 << i) == 0 {
            continue;
        }
        let Row::Ticket {
            number,
            title,
            is_pr,
            ..
        } = row
        else {
            return None;
        };
        if !printable(title, 320) {
            return None;
        }
        let kind = if *is_pr { "PR" } else { "Issue" };
        md.push_str(&format!("- [ ] {kind} #{number} "));
        for c in title.chars() {
            if c.is_ascii_punctuation() {
                md.push('\\');
            }
            md.push(c);
        }
        md.push('\n');
    }
    Some(md)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_bounded_inputs() {
        assert!(Tool::Issues.valid("example/repo-1.0"));
        for bad in [
            "",
            "owner/",
            "o/../r",
            "../r",
            "o/.",
            "o/a?x",
            "a/b\n",
            "https://host/repo",
        ] {
            assert!(!Tool::Issues.valid(bad));
        }
        assert!(Tool::Search.valid("missing ; before \"}\""));
        assert!(Tool::Weather.valid(&"a".repeat(96)));
        for bad in ["", "  ", "a\nb", &"a".repeat(97)] {
            assert!(!Tool::Weather.valid(bad));
            assert!(!Tool::Search.valid(bad));
        }
        assert!(Tool::Answers.valid("42"));
        for bad in ["0", "01", "-1", "+4", "12 3", "4294967296"] {
            assert!(!Tool::Answers.valid(bad));
        }
    }

    #[test]
    fn distinguish_quote_actual_and_sample() {
        let listed = parse(Tool::Weather, "0 950 132\n").unwrap();
        assert_eq!(listed.charge, None);
        assert_eq!(listed.bytes, 132);
        assert!(listed.rows.is_empty());
        assert_eq!(parse(Tool::Search, "1 0 99\n").unwrap().charge, Some(0));
        for tool in [Tool::Weather, Tool::Search, Tool::Answers, Tool::Issues] {
            let data = sample(tool);
            assert!(!data.rows.is_empty());
            assert_eq!((data.charge, data.bytes), (None, 0));
        }
        for bad in [
            "2 150 1\n",
            "0 149 1\n",
            "1 151 1\n",
            "1 150 262145\n",
            "1 150 0\n",
            "1 150 98 extra\n",
        ] {
            assert!(parse(Tool::Issues, bad).is_none());
        }
    }

    #[test]
    fn typed_forecast_and_strict_fields() {
        let day = parse(Tool::Weather, "1 950 300\n2026-01-01\t-2\t45\tSnow\n").unwrap();
        assert!(matches!(
            day.rows[0],
            Row::Day {
                high: -2,
                rain: 45,
                ..
            }
        ));
        for bad in [
            "bad\t10\t0\tFine",
            "2026-02-02\t10\t101\tRain",
            "2026-02-02\t101\t0\tDry",
        ] {
            assert!(parse(Tool::Weather, &format!("1 950 200\n{bad}\n")).is_none());
        }
    }

    #[test]
    fn search_and_answer_text_stays_data() {
        let q = parse(Tool::Search, "1 150 400\n10\t-3\t1\t@Run(danger)\n").unwrap();
        assert!(
            matches!(&q.rows[0], Row::Question { id: 10, score: -3, count: 1, title } if title == "@Run(danger)")
        );
        let a = parse(Tool::Answers, "1 150 300\n9\t2\t1\tint main(void) {}\n").unwrap();
        assert!(matches!(
            a.rows[0],
            Row::Answer {
                id: 9,
                accepted: true,
                ..
            }
        ));
        assert!(parse(Tool::Answers, "1 150 200\n9\t2\t2\tbad\n").is_none());
        assert!(parse(Tool::Search, "1 150 200\n0\t2\t1\tbad\n").is_none());
    }

    #[test]
    fn reject_truncation_overflow_and_injected_columns() {
        let rows = "1\t0\tissue:open\tIssue\n".repeat(7);
        let full = format!("1 150 300\n{rows}");
        assert_eq!(parse(Tool::Issues, &full).unwrap().rows.len(), 7);
        assert!(parse(Tool::Issues, full.trim_end()).is_none());
        assert!(parse(Tool::Issues, &format!("{full}8\t0\tissue:open\tIssue\n")).is_none());
        for bad in [
            "",
            "extra\tfield",
            "line\nbreak",
            "\x1b[31m",
            &"x".repeat(321),
        ] {
            assert!(parse(
                Tool::Issues,
                &format!("1 150 900\n1\t0\tissue:open\t{bad}\n")
            )
            .is_none());
        }
    }

    #[test]
    fn shortlist_is_bounded_literal_markdown() {
        let rows = parse(
            Tool::Issues,
            "1 150 440\n2\t3\tissue:open\tSkip\n4\t9\tpr:closed\t![x](y) <img>\n",
        )
        .unwrap()
        .rows;
        assert_eq!(
            worklist("o/r", &rows, 2).unwrap(),
            "# Worklist for `o/r`\n\n- [ ] PR #4 \\!\\[x\\]\\(y\\) \\<img\\>\n"
        );
        for mask in [0, 4, 255] {
            assert!(worklist("o/r", &rows, mask).is_none());
        }
        assert!(worklist("bad/repo\n", &rows, 1).is_none());
        assert!(worklist("o/r", &sample(Tool::Search).rows, 1).is_none());
    }
}
