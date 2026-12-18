//! These programs are private to the built-in windows. Their only host call
//! projects the current snapshot. No global tool, network or filesystem access.
extern crate alloc;
use super::desk_snapshot::{Row, Snapshot, Tool};
use alloc::{format, string::String, vec, vec::Vec};
use openui_core::{KernelHost, Value};

pub fn program(tool: Tool) -> &'static str {
    if tool == Tool::Weather {
        r#"$rain = 40
$heat = 30
days = Query("desk.snapshot", {rain: $rain, heat: $heat})
root = Window("Weather planner", 720, 510, [filters, pick, readings, plot])
filters = Row([Slider("Rain limit (%)", 0, 100, $rain), Slider("High limit (C)", -10, 50, $heat)])
pick = Callout(days.tone, days.pick, days.detail)
readings = Table([Col("Date", days.dates), Col("High", days.highs), Col("Rain", days.chances), Col("Forecast", days.conditions)])
plot = BarChart(days.labels, days.rain, null, null, null, 72)
"#
    } else {
        r#"item = Query("desk.snapshot", {})
root = Window("Desk", 720, 510, [summary, focus, list])
summary = Row([Stat(item.kind, item.id, item.position), Stat(item.metric, item.value, item.note), Stat(item.context, item.extra, item.hint)])
focus = Callout("info", item.heading, item.detail)
list = Table([Col("Item", item.ids), Col("Activity", item.activity), Col("Status", item.states)])
"#
    }
}

pub struct View<'a> {
    pub snapshot: &'a Snapshot,
    pub index: usize,
    pub selected: u8,
}

fn text(t: impl Into<String>) -> Value {
    Value::Str(t.into())
}

impl KernelHost for View<'_> {
    fn syscall(&mut self, _: &str, _: &Value) -> Value {
        Value::Null
    }
    fn query(&mut self, name: &str, args: &Value) -> Option<Value> {
        if name != "desk.snapshot" {
            return None;
        }
        let rows = &self.snapshot.rows;
        let current = rows.get(self.index)?;
        if matches!(current, Row::Day { .. }) {
            let limit = args.get_field("rain").as_i64();
            let max = args.get_field("heat").as_i64();
            let mut best: Option<(u32, &String, &i32, &String)> = None;
            let (mut dates, mut highs, mut chances, mut conditions, mut labels, mut values) = (
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            );
            for (i, row) in rows.iter().enumerate() {
                let Row::Day {
                    date,
                    high,
                    rain,
                    condition,
                } = row
                else {
                    return None;
                };
                if *rain as i64 <= limit
                    && *high as i64 <= max
                    && best.is_none_or(|(prev, ..)| *rain < prev)
                {
                    best = Some((*rain, date, high, condition));
                }
                if (self.index..self.index + 4).contains(&i) {
                    dates.push(text(date));
                    highs.push(text(format!("{high} C")));
                    chances.push(text(format!("{rain}%")));
                    conditions.push(text(condition));
                }
                labels.push(text(format!("{}  {rain}%", date.get(5..)?)));
                values.push(Value::Num(*rain as f64));
            }
            let (tone, pick, detail) = match best {
                Some((rain, date, high, condition)) => (
                    "success",
                    format!("Lowest rain chance within limits   /   {date}"),
                    format!(
                        "{condition}   |   {high} C high   |   {rain}% chance of precipitation"
                    ),
                ),
                None => (
                    "warn",
                    "No day fits both limits".into(),
                    "Adjust either slider to compare the same forecast for free.".into(),
                ),
            };
            return Some(Value::object_from(vec![
                ("tone", text(tone)),
                ("pick", text(pick)),
                ("detail", text(detail)),
                ("dates", Value::Array(dates)),
                ("highs", Value::Array(highs)),
                ("chances", Value::Array(chances)),
                ("conditions", Value::Array(conditions)),
                ("labels", Value::Array(labels)),
                ("rain", Value::Array(values)),
            ]));
        }

        let (kind, metric, context, heading, detail, hint) = match current {
            Row::Question { title, .. } => (
                "Question",
                "Score",
                "Answers",
                "Stack Overflow",
                title,
                "Tab selects Answers",
            ),
            Row::Answer { body, .. } => (
                "Answer",
                "Score",
                "Status",
                "Answer excerpt",
                body,
                "Read only",
            ),
            Row::Ticket { title, is_pr, .. } => (
                if *is_pr { "Pull request" } else { "Issue" },
                "Comments",
                "Shortlist",
                "GitHub",
                title,
                "Tab adds or removes",
            ),
            _ => return None,
        };
        let (mut ids, mut activity, mut states) = (Vec::new(), Vec::new(), Vec::new());
        let mut fields = vec![
            ("kind", text(kind)),
            ("metric", text(metric)),
            ("context", text(context)),
            ("heading", text(heading)),
            ("detail", text(detail)),
            ("hint", text(hint)),
            ("note", text("Up / Down to browse")),
            (
                "position",
                text(format!("{} of {}", self.index + 1, rows.len())),
            ),
        ];
        // Keep the selected record visible even with a seven-row snapshot.
        let start = self
            .index
            .saturating_sub(1)
            .min(rows.len().saturating_sub(3));
        for (i, row) in rows.iter().enumerate().skip(start).take(3) {
            let (number, value, extra, state) = match row {
                Row::Question {
                    id, score, count, ..
                } => (
                    *id,
                    *score as i64,
                    format!("{count}"),
                    if *count == 1 {
                        "1 answer".into()
                    } else {
                        format!("{count} answers")
                    },
                ),
                Row::Answer {
                    id,
                    score,
                    accepted,
                    ..
                } => {
                    let s = if *accepted { "Accepted" } else { "Community" };
                    (*id, *score as i64, s.into(), s.into())
                }
                Row::Ticket {
                    number,
                    comments,
                    is_pr,
                    state,
                    ..
                } => (
                    *number,
                    *comments as i64,
                    format!("{} selected", self.selected.count_ones()),
                    format!(
                        "{}  /  {state}{}",
                        if *is_pr { "PR" } else { "Issue" },
                        if self.selected & (1 << i) != 0 {
                            "  /  selected"
                        } else {
                            ""
                        }
                    ),
                ),
                _ => return None,
            };
            if i == self.index {
                fields.extend([
                    ("id", text(format!("#{number}"))),
                    ("value", Value::Num(value as f64)),
                    ("extra", text(extra)),
                ]);
            }
            ids.push(text(format!(
                "{}#{number}",
                if i == self.index { "> " } else { "" }
            )));
            activity.push(text(format!("{metric}  {value}")));
            states.push(text(state));
        }
        fields.extend([
            ("ids", Value::Array(ids)),
            ("activity", Value::Array(activity)),
            ("states", Value::Array(states)),
        ]);
        Some(Value::object_from(fields))
    }
}
