//! Bounded, declarative file-viewer definitions and local row filtering.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::parser::parse_bounded_statement;
use crate::Expr;

const MAX_SOURCE: usize = 256;
const MAX_TEXT: usize = 64 * 1024;
const MAX_FILTER: usize = 256;
const MAX_RECORDS: usize = 1024;
const MAX_COLUMNS: usize = 64;
const MAX_FIELD: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Viewer {
    pub title: String,
    pub csv: bool,
    pub errors: bool,
}

pub struct Rows {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Viewer {
    pub fn parse(source: &str) -> Result<Self, String> {
        if source.len() > MAX_SOURCE {
            return Err("FileViewer definition is too long".into());
        }
        if source
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//") && !line.starts_with('#'))
            .count()
            != 1
        {
            return Err("Use exactly one FileViewer root statement".into());
        }
        let statement = parse_bounded_statement(source)?;
        if statement.name != "root" || statement.is_var {
            return Err("FileViewer must be assigned to root".into());
        }
        let Expr::Call { name, args } = statement.expr else {
            return Err("Expected FileViewer(title, Lines() or Csv(), controls)".into());
        };
        if name != "FileViewer" {
            return Err("Expected a FileViewer root".into());
        }
        let [Expr::Str(title), Expr::Call {
            name: mode,
            args: mode_args,
        }, Expr::Array(controls)] = args.as_slice()
        else {
            return Err("Expected FileViewer(title, Lines() or Csv(), controls)".into());
        };
        if title.is_empty()
            || title.trim() != title
            || title.contains(['/', '\\', '"'])
            || title.len() > 24
            || !title
                .bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        {
            return Err("FileViewer title must be safe ASCII and at most 24 bytes".into());
        }
        if !mode_args.is_empty() {
            return Err("Lines() and Csv() take no arguments".into());
        }
        let csv = match mode.as_str() {
            "Lines" => false,
            "Csv" => true,
            _ => return Err("FileViewer mode must be Lines() or Csv()".into()),
        };
        let mut search = false;
        let mut errors = false;
        for control in controls {
            let Expr::Call { name, args } = control else {
                return Err("FileViewer controls must be Search() or ErrorsOnly()".into());
            };
            if !args.is_empty() {
                return Err("FileViewer controls take no arguments".into());
            }
            let seen = match name.as_str() {
                "Search" => &mut search,
                "ErrorsOnly" => &mut errors,
                _ => return Err("Unsupported FileViewer control".into()),
            };
            if *seen {
                return Err("Duplicate FileViewer control".into());
            }
            *seen = true;
        }
        if !search || errors == csv {
            return Err("Use Search and ErrorsOnly for logs, Search for CSV".into());
        }
        Ok(Self {
            title: title.clone(),
            csv,
            errors,
        })
    }

    pub fn rows(&self, text: &str, filter: &str, errors_only: bool) -> Result<Rows, String> {
        if text.len() > MAX_TEXT {
            return Err("Viewer input exceeds 64 KiB".into());
        }
        if filter.len() > MAX_FILTER {
            return Err("Viewer filter is too long".into());
        }
        let mut records = if self.csv {
            parse_csv(text)?
        } else {
            parse_lines(text)?
        };
        let header = if self.csv && !records.is_empty() {
            records.remove(0)
        } else {
            Vec::new()
        };
        if self.csv && (header.is_empty() || records.iter().any(|r| r.len() != header.len())) {
            return Err("CSV needs a header and consistent column counts".into());
        }
        if errors_only && !self.errors {
            return Err("No ErrorsOnly control".into());
        }
        records.retain(|record| {
            (filter.is_empty() || record.iter().any(|field| contains(field, filter)))
                && (!errors_only || record.iter().any(|field| contains(field, "ERROR")))
        });
        Ok(Rows {
            header,
            rows: records,
        })
    }
}

fn parse_lines(text: &str) -> Result<Vec<Vec<String>>, String> {
    let mut records = Vec::new();
    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.len() > MAX_FIELD {
            return Err("Viewer field is too long".into());
        }
        push_record(&mut records, alloc::vec![line.to_string()])?;
    }
    Ok(records)
}

fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, String> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let bytes = text.as_bytes();
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut after_quote = false;
    let mut at_field_start = true;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if quoted {
            if byte == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    push_char(&mut field, '"')?;
                    i += 2;
                    continue;
                }
                quoted = false;
                after_quote = true;
            } else {
                i += push_char_at(&mut field, text, i)?;
                continue;
            }
            i += 1;
            continue;
        }
        if after_quote && byte != b',' && byte != b'\n' && byte != b'\r' {
            return Err("CSV has characters after a closing quote".into());
        }
        match byte {
            b'"' if at_field_start => {
                quoted = true;
                at_field_start = false;
                i += 1;
            }
            b'"' => return Err("CSV quote must start a quoted field".into()),
            b',' => {
                push_column(&mut record, core::mem::take(&mut field))?;
                after_quote = false;
                at_field_start = true;
                i += 1;
            }
            b'\n' | b'\r' => {
                if byte == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                push_column(&mut record, core::mem::take(&mut field))?;
                push_record(&mut records, core::mem::take(&mut record))?;
                after_quote = false;
                at_field_start = true;
                i += 1;
            }
            _ => {
                i += push_char_at(&mut field, text, i)?;
                at_field_start = false;
            }
        }
    }
    if quoted {
        return Err("CSV has an unterminated quoted field".into());
    }
    if !record.is_empty() || !field.is_empty() || after_quote || !at_field_start {
        push_column(&mut record, field)?;
        push_record(&mut records, record)?;
    }
    Ok(records)
}

fn push_column(record: &mut Vec<String>, field: String) -> Result<(), String> {
    if record.len() == MAX_COLUMNS {
        return Err("Viewer row has too many columns".into());
    }
    record.push(field);
    Ok(())
}

fn push_record(records: &mut Vec<Vec<String>>, record: Vec<String>) -> Result<(), String> {
    if records.len() == MAX_RECORDS {
        return Err("Viewer input has too many rows".into());
    }
    records.push(record);
    Ok(())
}

fn push_char(field: &mut String, ch: char) -> Result<(), String> {
    if field.len() + ch.len_utf8() > MAX_FIELD {
        return Err("Viewer field is too long".into());
    }
    field.push(ch);
    Ok(())
}

fn push_char_at(field: &mut String, text: &str, index: usize) -> Result<usize, String> {
    let ch = text[index..]
        .chars()
        .next()
        .ok_or("Invalid UTF-8 in viewer field")?;
    push_char(field, ch)?;
    Ok(ch.len_utf8())
}

fn contains(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    !needle.is_empty()
        && haystack
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_the_declarative_viewer_grammar() {
        let lines =
            Viewer::parse(r#"root = FileViewer("Log viewer", Lines(), [Search(), ErrorsOnly()])"#)
                .unwrap();
        assert_eq!(lines.title, "Log viewer");
        assert!(!lines.csv && lines.errors);
        let csv = Viewer::parse(r#"root = FileViewer("CSV viewer", Csv(), [Search()])"#).unwrap();
        assert!(csv.csv && !csv.errors);

        for source in [
            r#"root = FileViewer("/var/log", Lines(), [Search(), ErrorsOnly()])"#,
            r#"root = FileViewer("Empty", Lines(), [])"#,
            r#"root = FileViewer("Bad", Csv(), [Search(), ErrorsOnly()])"#,
            r#"root = FileViewer("Log", Lines(), [Search(), ErrorsOnly(), Query("sys.cpu")])"#,
            r#"root = FileViewer("Log", File("/var/log"), [])"#,
            r#"root = FileViewer("Log", Lines(), [Open("/var/log")])"#,
            r#"root = FileViewer("Log", Lines(), [Eval("1")])"#,
            r#"other = FileViewer("Log", Lines(), [])"#,
            r#"root = Window("Log", [])"#,
            r#"root = FileViewer("Log", Lines(), [])
root = FileViewer("Other", Lines(), [])"#,
        ] {
            assert!(Viewer::parse(source).is_err(), "accepted {source}");
        }
    }

    #[test]
    fn filters_lines_case_insensitively_and_for_errors() {
        let viewer =
            Viewer::parse(r#"root = FileViewer("Log", Lines(), [Search(), ErrorsOnly()])"#)
                .unwrap();
        assert_eq!(
            viewer
                .rows("INFO api\nERROR api", "api", false)
                .unwrap()
                .rows
                .len(),
            2
        );
        assert_eq!(
            viewer
                .rows("INFO api\nERROR api", "api", true)
                .unwrap()
                .rows
                .len(),
            1
        );
        let rows = viewer
            .rows("info\nError: disk\nERROR: net\nwarning", "error", false)
            .unwrap();
        assert!(rows.header.is_empty());
        assert_eq!(
            rows.rows,
            alloc::vec![
                alloc::vec!["Error: disk".to_string()],
                alloc::vec!["ERROR: net".to_string()]
            ]
        );
        let errors = viewer.rows("info\nError: disk\nwarning", "", true).unwrap();
        assert_eq!(
            errors.rows,
            alloc::vec![alloc::vec!["Error: disk".to_string()]]
        );
    }

    #[test]
    fn parses_and_filters_quoted_csv() {
        let viewer = Viewer::parse(r#"root = FileViewer("CSV", Csv(), [Search()])"#).unwrap();
        let rows = viewer
            .rows(
                "name,message\r\nalpha,\"hello, world\"\r\nbeta,\"say \"\"ERROR\"\"\"\n",
                "hello",
                false,
            )
            .unwrap();
        assert_eq!(
            rows.header,
            alloc::vec!["name".to_string(), "message".to_string()]
        );
        assert_eq!(
            rows.rows,
            alloc::vec![alloc::vec!["alpha".to_string(), "hello, world".to_string()]]
        );
        assert!(viewer.rows("a,b\n1,\"unterminated", "", false).is_err());
    }
}
