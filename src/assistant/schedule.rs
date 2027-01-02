//! The assistant's schedules: prompts it gets on its own at a time of day, once or repeatedly.
//!
//! They live in one file on the machine whose oxi server runs them (`data_dir/assistant`), so
//! the phone and every desktop connected to that server see the same list. Repeating ones use
//! the five cron fields in the server's local time.

use super::replica::{self, Deletes, Replica};
use std::path::PathBuf;

use chrono::{
    DateTime, Datelike as _, Duration, Local, NaiveDateTime, TimeZone as _, Timelike as _,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Schedules kept at most; a runaway conversation should not fill the day with turns.
pub const MAX_SCHEDULES: usize = 50;
/// Closest two runs of one schedule may be.
const MIN_GAP_MINUTES: i64 = 5;
const MAX_TITLE: usize = 80;
const MAX_PROMPT: usize = 8_000;
/// A run this late says so in its prompt (the computer slept, or oxi was not running).
const LATE_AFTER_SECS: i64 = 10 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub updated_at: i64,
    pub title: String,
    /// What the assistant is asked each time.
    pub prompt: String,
    /// Five cron fields, local time; `None` for a one-time schedule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    pub enabled: bool,
    /// Unix seconds of the next run; `None` once a one-time schedule ran, or while paused.
    #[serde(default)]
    pub next_run: Option<i64>,
    #[serde(default)]
    pub last_run: Option<i64>,
    pub created: i64,
}

impl Schedule {
    /// "Weekdays at 08:00", "Every 30 minutes", "Once".
    pub fn when(&self) -> String {
        match self.cron.as_deref() {
            Some(cron) => Cron::parse(cron).map_or_else(|_| cron.to_string(), |c| c.describe(cron)),
            None => "Once".to_string(),
        }
    }

    pub fn to_wire(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "prompt": self.prompt,
            "cron": self.cron,
            "when": self.when(),
            "enabled": self.enabled,
            "next_run": self.next_run,
            "last_run": self.last_run,
        })
    }

    /// One line for the assistant.
    pub fn line(&self) -> String {
        let next = match self.next_run {
            Some(at) if self.enabled => format!("next {}", local_time(at)),
            _ if self.cron.is_none() && self.last_run.is_some() => "done".to_string(),
            _ => "paused".to_string(),
        };
        format!(
            "[{}] {} \u{2014} {}, {next}",
            self.id,
            self.title,
            self.when()
        )
    }
}

/// The message a due schedule puts in the assistant's chat. Its first line is what the chat
/// shows (see [`crate::assistant::scheduled_title`]).
pub fn due_message(schedule: &Schedule, due: i64, now: i64) -> String {
    let late = if now - due > LATE_AFTER_SECS {
        format!(
            " It was due {} and runs late, because the server was not running, asleep or busy.",
            local_time(due)
        )
    } else {
        String::new()
    };
    format!(
        "{}{}\nThis is a scheduled run ({}), not a message the user just typed. They may not be \
         at the chat: do not ask questions, do the work and answer with the result itself.{late}\n\n{}",
        super::SCHEDULED_PREFIX,
        schedule.title,
        schedule.when(),
        schedule.prompt
    )
}

pub fn local_time(secs: i64) -> String {
    match Local.timestamp_opt(secs, 0).single() {
        Some(at) => at.format("%a %Y-%m-%d %H:%M").to_string(),
        None => "?".to_string(),
    }
}

/// What a create or update call sets; absent fields stay as they are.
#[derive(Default)]
pub struct Change {
    pub title: Option<String>,
    pub prompt: Option<String>,
    pub cron: Option<String>,
    pub at: Option<String>,
    pub enabled: Option<bool>,
}

impl Change {
    pub fn from_args(args: &Value) -> Self {
        let text = |key: &str| {
            args[key]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Self {
            title: text("title"),
            prompt: text("prompt"),
            cron: text("cron"),
            at: text("at"),
            enabled: args["enabled"].as_bool(),
        }
    }
}

/// The schedules file. Only the server writes it.
#[derive(Clone)]
pub struct Store {
    tombstones: Deletes,
    path: PathBuf,
    items: Vec<Schedule>,
    /// The file exists but could not be read: nothing is written over it.
    broken: bool,
}

impl Store {
    pub fn load(path: PathBuf) -> Self {
        let (mut items, tombstones, broken) = match std::fs::read(&path) {
            Ok(bytes) => match replica::decode::<Schedule>(&bytes) {
                Ok(v) => (v.items, v.tombstones, false),
                Err(e) => {
                    log::warn!("assistant schedules {}: {e}", path.display());
                    (Vec::new(), Deletes::new(), true)
                }
            },
            Err(e) => (
                Vec::new(),
                Deletes::new(),
                e.kind() != std::io::ErrorKind::NotFound,
            ),
        };
        for item in &mut items {
            if item.updated_at == 0 {
                item.updated_at = item.created;
            }
            if item.id.is_empty() {
                item.id = format!(
                    "s{}",
                    crate::assistant::replica::digest(serde_json::to_vec(&item).unwrap())
                );
            }
        }
        Self {
            tombstones,
            path,
            items,
            broken,
        }
    }

    pub fn default_path() -> PathBuf {
        super::data_dir().join("schedules.json")
    }

    #[cfg(test)]
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn items(&self) -> &[Schedule] {
        &self.items
    }

    /// Whether anything is still going to run.
    pub fn waiting(&self) -> bool {
        self.items.iter().any(|s| s.enabled && s.next_run.is_some())
    }

    pub fn create(&mut self, change: Change, now: DateTime<Local>) -> Result<Schedule, String> {
        // One-time schedules that ran are only kept while there is room.
        if self.items.len() >= MAX_SCHEDULES
            && let Some(done) = self
                .items
                .iter()
                .position(|s| s.cron.is_none() && s.next_run.is_none() && s.last_run.is_some())
        {
            self.delete(&self.items[done].id.clone())?;
        }
        if self.items.len() >= MAX_SCHEDULES {
            return Err(format!(
                "There are already {MAX_SCHEDULES} schedules. Delete one first."
            ));
        }
        let mut schedule = Schedule {
            id: format!("s{:032x}", rand::random::<u128>()),
            updated_at: now.timestamp(),
            title: String::new(),
            prompt: String::new(),
            cron: None,
            enabled: true,
            next_run: None,
            last_run: None,
            created: now.timestamp(),
        };
        if change.title.is_none() || change.prompt.is_none() {
            return Err("title and prompt are required.".into());
        }
        if change.cron.is_none() && change.at.is_none() {
            return Err("Give either cron (repeating) or at (once).".into());
        }
        apply(&mut schedule, change, now)?;
        self.items.push(schedule.clone());
        self.save().inspect_err(|_| {
            self.items.pop();
        })?;
        Ok(schedule)
    }

    pub fn update(
        &mut self,
        id: &str,
        change: Change,
        now: DateTime<Local>,
    ) -> Result<Schedule, String> {
        let index = self.index(id)?;
        let before = self.items[index].clone();
        let mut schedule = before.clone();
        apply(&mut schedule, change, now)?;
        schedule.updated_at = now.timestamp().max(before.updated_at.saturating_add(1));
        self.items[index] = schedule.clone();
        self.save().inspect_err(|_| self.items[index] = before)?;
        Ok(schedule)
    }

    pub fn delete(&mut self, id: &str) -> Result<Schedule, String> {
        let index = self.index(id)?;
        let removed = self.items.remove(index);
        let deletes = self.tombstones.clone();
        self.tombstones.insert(
            removed.id.clone(),
            Local::now()
                .timestamp()
                .max(removed.updated_at.saturating_add(1)),
        );
        self.save().inspect_err(|_| {
            self.tombstones = deletes;
            self.items.insert(index, removed.clone());
        })?;
        Ok(removed)
    }

    /// The schedule due the longest at `now`, with the time it was due.
    pub fn due(&self, now: i64) -> Option<(Schedule, i64)> {
        self.items
            .iter()
            .filter(|s| s.enabled)
            .filter_map(|s| s.next_run.filter(|at| *at <= now).map(|at| (s, at)))
            .min_by_key(|(_, at)| *at)
            .map(|(s, at)| (s.clone(), at))
    }

    /// `id` ran at `now`. Runs missed meanwhile are not made up for one by one.
    pub fn ran(&mut self, id: &str, now: DateTime<Local>) -> Result<(), String> {
        let index = self.index(id)?;
        let before = self.items[index].clone();
        let schedule = &mut self.items[index];
        schedule.last_run = schedule.last_run.max(Some(now.timestamp()));
        schedule.next_run = schedule
            .cron
            .as_deref()
            .and_then(|cron| Cron::parse(cron).ok())
            .and_then(|cron| cron.next_after(now))
            .map(|at| at.timestamp());
        // A one-time schedule is done.
        schedule.enabled &= schedule.next_run.is_some();
        self.save().inspect_err(|_| self.items[index] = before)
    }

    pub fn get(&self, id: &str) -> Result<Schedule, String> {
        self.index(id).map(|i| self.items[i].clone())
    }

    fn index(&self, id: &str) -> Result<usize, String> {
        let id = id.trim().trim_matches(['[', ']']);
        self.items
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| format!("No schedule with id `{id}`."))
    }

    pub fn snapshot(&self) -> Result<Replica<Schedule>, String> {
        if self.broken {
            return Err(format!("Unreadable {}", self.path.display()));
        }
        Ok(Replica {
            items: self.items.clone(),
            tombstones: self.tombstones.clone(),
        })
    }

    pub fn merge(&mut self, remote: Replica<Schedule>) -> Result<(), String> {
        let before = self.snapshot()?;
        let mut next = self.clone();
        replica::merge_deletes(&mut next.tombstones, remote.tombstones);
        for mut item in remote.items {
            if item.id.is_empty() {
                return Err("Missing schedule id".into());
            }
            if let Some(old) = next.items.iter_mut().find(|e| e.id == item.id) {
                let last = old.last_run.max(item.last_run);
                if (old.updated_at, json!(old).to_string())
                    > (item.updated_at, json!(item).to_string())
                {
                    item = old.clone();
                }
                item.last_run = last;
                *old = item;
            } else {
                next.items.push(item);
            }
        }
        next.items
            .retain(|e| next.tombstones.get(&e.id).is_none_or(|t| *t < e.updated_at));
        for s in &mut next.items {
            if let Some(cron) = &s.cron {
                let base = s.updated_at.max(s.last_run.unwrap_or_default());
                let when = Local
                    .timestamp_opt(base, 0)
                    .single()
                    .ok_or("Invalid schedule timestamp")?;
                s.next_run = if s.enabled {
                    Some(
                        Cron::parse(cron)?
                            .next_after(when)
                            .ok_or("No next run")?
                            .timestamp(),
                    )
                } else {
                    None
                };
            } else if s
                .last_run
                .is_some_and(|last| s.next_run.is_none_or(|due| due <= last))
            {
                s.enabled = false;
                s.next_run = None;
            }
        }
        if before != next.snapshot()? {
            next.save()?;
            *self = next;
        }
        Ok(())
    }

    fn save(&self) -> Result<(), String> {
        if self.broken {
            return Err(format!(
                "{} could not be read, so it is left as it is. Fix or move it, then restart the \
                 oxi server.",
                self.path.display()
            ));
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let bytes = serde_json::to_vec_pretty(&self.snapshot()?).map_err(|e| e.to_string())?;
        crate::fsutil::write_atomic(&self.path, &bytes).map_err(|e| e.to_string())
    }
}

fn apply(schedule: &mut Schedule, change: Change, now: DateTime<Local>) -> Result<(), String> {
    if let Some(title) = change.title {
        schedule.title = title
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(MAX_TITLE)
            .collect();
    }
    if let Some(prompt) = change.prompt {
        if prompt.len() > MAX_PROMPT {
            return Err(format!(
                "The prompt is over {MAX_PROMPT} bytes; shorten it."
            ));
        }
        schedule.prompt = prompt;
    }
    if change.cron.is_some() && change.at.is_some() {
        return Err("Give cron or at, not both.".into());
    }
    if let Some(enabled) = change.enabled {
        schedule.enabled = enabled;
    }
    if let Some(text) = change.cron {
        let cron = Cron::parse(&text)?;
        cron.check_gap(now)?;
        schedule.cron = Some(text);
    }
    if let Some(at) = change.at {
        let at = parse_at(&at)?;
        if at <= now {
            return Err(format!(
                "{} is in the past; it is now {}.",
                at.format("%Y-%m-%d %H:%M"),
                now.format("%Y-%m-%d %H:%M")
            ));
        }
        schedule.cron = None;
        schedule.next_run = Some(at.timestamp());
        return Ok(());
    }
    if let Some(cron) = schedule.cron.as_deref() {
        // Also after a pause: it picks up at the next time, not at the ones that went by.
        schedule.next_run = if schedule.enabled {
            let next = Cron::parse(cron)?.next_after(now);
            Some(next.ok_or("That time never comes.")?.timestamp())
        } else {
            None
        };
    } else if schedule.enabled && schedule.next_run.is_none_or(|at| at <= now.timestamp()) {
        return Err("Its time has passed; give a new `at`.".into());
    }
    Ok(())
}

/// Local `2026-12-22T09:00`, or RFC 3339 with an offset.
fn parse_at(text: &str) -> Result<DateTime<Local>, String> {
    if let Ok(at) = DateTime::parse_from_rfc3339(text) {
        return Ok(at.with_timezone(&Local));
    }
    let naive = [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ]
    .iter()
    .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
    .ok_or_else(|| format!("`{text}` is not a time like 2026-12-22T09:00."))?;
    to_local(naive).ok_or_else(|| format!("`{text}` does not exist in this time zone."))
}

/// The moment a wall-clock time stands for. The hour skipped in spring runs an hour later; the
/// one repeated in autumn counts the first time.
fn to_local(naive: NaiveDateTime) -> Option<DateTime<Local>> {
    Local.from_local_datetime(&naive).earliest().or_else(|| {
        Local
            .from_local_datetime(&(naive + Duration::hours(1)))
            .earliest()
    })
}

/// The weekdays of [`Weekly`], bit 0 being Sunday, when it is every day.
pub const EVERY_DAY: u8 = 0b111_1111;

/// Once a day at a set time, on some or all days of the week: the crons a form can show without
/// their five fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Weekly {
    pub hour: u32,
    pub minute: u32,
    /// Bit 0 is Sunday.
    pub weekdays: u8,
}

impl Weekly {
    /// `None` when `cron` says anything else.
    pub fn from_cron(cron: &str) -> Option<Self> {
        let cron = Cron::parse(cron).ok()?;
        let any_month = cron.months.count_ones() == 12;
        // With both days restricted either one is enough, which is no longer weekly.
        let any_day = cron.any_day && cron.days.count_ones() == 31;
        let once = cron.minutes.count_ones() == 1 && cron.hours.count_ones() == 1;
        (any_month && any_day && once).then(|| Self {
            hour: cron.hours.trailing_zeros(),
            minute: cron.minutes.trailing_zeros(),
            weekdays: cron.weekdays as u8,
        })
    }

    pub fn to_cron(self) -> String {
        let days: Vec<String> = (0..7)
            .filter(|day| self.weekdays & (1 << day) != 0)
            .map(|day| day.to_string())
            .collect();
        let days = if self.weekdays == EVERY_DAY {
            "*".to_string()
        } else {
            days.join(",")
        };
        format!("{} {} * * {days}", self.minute, self.hour)
    }
}

/// Minute, hour, day of month, month, day of week.
#[derive(Debug, PartialEq, Eq)]
struct Cron {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    /// Bit 0 is Sunday.
    weekdays: u64,
    any_day: bool,
    any_weekday: bool,
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

impl Cron {
    fn parse(text: &str) -> Result<Self, String> {
        let fields: Vec<&str> = text.split_whitespace().collect();
        let [minutes, hours, days, months, weekdays] = fields[..] else {
            return Err(format!(
                "`{text}` needs five cron fields: minute hour day-of-month month day-of-week."
            ));
        };
        let bad = |what: &str, field: &str| format!("Bad {what} `{field}` in cron `{text}`.");
        let mut weekday_bits =
            field(weekdays, 0, 7, &WEEKDAYS, 0).ok_or_else(|| bad("day of week", weekdays))?;
        // 7 is Sunday too.
        if weekday_bits & (1 << 7) != 0 {
            weekday_bits = (weekday_bits & !(1 << 7)) | 1;
        }
        Ok(Self {
            minutes: field(minutes, 0, 59, &[], 0).ok_or_else(|| bad("minute", minutes))?,
            hours: field(hours, 0, 23, &[], 0).ok_or_else(|| bad("hour", hours))?,
            days: field(days, 1, 31, &[], 0).ok_or_else(|| bad("day of month", days))?,
            months: field(months, 1, 12, &MONTHS, 1).ok_or_else(|| bad("month", months))?,
            weekdays: weekday_bits,
            any_day: days.starts_with('*'),
            any_weekday: weekdays.starts_with('*'),
        })
    }

    fn day_matches(&self, at: NaiveDateTime) -> bool {
        if self.months & (1 << at.month()) == 0 {
            return false;
        }
        let day = self.days & (1 << at.day()) != 0;
        let weekday = self.weekdays & (1 << at.weekday().num_days_from_sunday()) != 0;
        // As cron does: with both restricted, either one is enough.
        if self.any_day || self.any_weekday {
            day && weekday
        } else {
            day || weekday
        }
    }

    fn next_naive(&self, after: NaiveDateTime) -> Option<NaiveDateTime> {
        let mut at = after.with_second(0)?.with_nanosecond(0)? + Duration::minutes(1);
        // Feb 29 can be eight years away.
        let limit = after + Duration::days(366 * 8 + 1);
        while at <= limit {
            if !self.day_matches(at) {
                at = at.date().succ_opt()?.and_hms_opt(0, 0, 0)?;
            } else if self.hours & (1 << at.hour()) == 0 {
                at = at.with_minute(0)? + Duration::hours(1);
            } else if self.minutes & (1 << at.minute()) == 0 {
                at += Duration::minutes(1);
            } else {
                return Some(at);
            }
        }
        None
    }

    fn next_after(&self, after: DateTime<Local>) -> Option<DateTime<Local>> {
        let mut naive = after.naive_local();
        // More than once only around a clock change, where a later wall time can be an
        // earlier moment.
        for _ in 0..200 {
            naive = self.next_naive(naive)?;
            if let Some(at) = to_local(naive).filter(|at| *at > after) {
                return Some(at);
            }
        }
        None
    }

    fn check_gap(&self, now: DateTime<Local>) -> Result<(), String> {
        let mut at = now.naive_local();
        let mut previous: Option<NaiveDateTime> = None;
        // Enough to see a whole day of the most frequent pattern allowed.
        for _ in 0..(24 * 60 / MIN_GAP_MINUTES + 2) {
            let Some(next) = self.next_naive(at) else {
                break;
            };
            if previous.is_some_and(|p| next - p < Duration::minutes(MIN_GAP_MINUTES)) {
                return Err(format!(
                    "Runs must be at least {MIN_GAP_MINUTES} minutes apart."
                ));
            }
            previous = Some(next);
            at = next;
        }
        previous.map(|_| ()).ok_or("That time never comes.".into())
    }

    fn describe(&self, text: &str) -> String {
        let fields: Vec<&str> = text.split_whitespace().collect();
        let list = |bits: u64| {
            (0..64)
                .filter(|i| bits & (1 << i) != 0)
                .collect::<Vec<u32>>()
        };
        let (minutes, hours) = (list(self.minutes), list(self.hours));
        let any_month = fields.get(3) == Some(&"*");
        let every = |field: &str| field.strip_prefix("*/").and_then(|n| n.parse::<u32>().ok());
        let days = match (self.any_day, self.any_weekday) {
            _ if !any_month => return text.to_string(),
            (true, true) if fields[2] == "*" && fields[4] == "*" => "Every day".to_string(),
            (true, false) if fields[2] == "*" => match self.weekdays {
                0b011_1110 => "Weekdays".to_string(),
                0b100_0001 => "Weekends".to_string(),
                bits => list(bits)
                    .into_iter()
                    .map(|d| WEEKDAYS[d as usize])
                    .collect::<Vec<_>>()
                    .join(", "),
            },
            (false, true) if fields[4] == "*" => {
                let days = list(self.days);
                let days: Vec<String> = days.iter().map(u32::to_string).collect();
                format!("Monthly on day {}", days.join(", "))
            }
            _ => return text.to_string(),
        };
        let all_day = fields[1] == "*";
        let time = if let (Some(n), true) = (every(fields[0]), all_day) {
            format!("every {n} minutes")
        } else if let ([minute], true) = (&minutes[..], all_day) {
            format!("every hour at :{minute:02}")
        } else if let ([minute], Some(n)) = (&minutes[..], every(fields[1])) {
            format!("every {n} hours at :{minute:02}")
        } else if minutes.len() * hours.len() <= 4 {
            let times: Vec<String> = hours
                .iter()
                .flat_map(|h| minutes.iter().map(move |m| format!("{h:02}:{m:02}")))
                .collect();
            return format!("{days} at {}", times.join(", "));
        } else {
            return text.to_string();
        };
        if days == "Every day" {
            let mut time = time;
            time.replace_range(..1, "E");
            time
        } else {
            format!("{days}, {time}")
        }
    }
}

/// The bits a cron field sets: `*`, `5`, `1-5`, `*/15`, `9-17/2`, `mon,wed`, combined by commas.
/// `names` stand for the numbers from `first_name` on.
fn field(text: &str, min: u32, max: u32, names: &[&str], first_name: u32) -> Option<u64> {
    let number = |s: &str| {
        let value = match names.iter().position(|n| n.eq_ignore_ascii_case(s)) {
            Some(i) => i as u32 + first_name,
            None => s.parse().ok()?,
        };
        (min..=max).contains(&value).then_some(value)
    };
    let mut bits = 0u64;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (range, step.parse::<u32>().ok().filter(|s| *s > 0)?),
            None => (part, 1),
        };
        let (from, to) = if range == "*" {
            (min, max)
        } else if let Some((from, to)) = range.split_once('-') {
            (number(from)?, number(to)?)
        } else {
            let from = number(range)?;
            // `5/15` runs from 5 on.
            (from, if part.contains('/') { max } else { from })
        };
        if from > to {
            return None;
        }
        for value in (from..=to).step_by(step as usize) {
            bits |= 1 << value;
        }
    }
    Some(bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_of_day_on_set_weekdays_is_told_from_other_crons() {
        let weekly = |hour, minute, weekdays| {
            Some(Weekly {
                hour,
                minute,
                weekdays,
            })
        };
        assert_eq!(Weekly::from_cron("5 8 * * *"), weekly(8, 5, EVERY_DAY));
        assert_eq!(Weekly::from_cron("0 9 * * 1-5"), weekly(9, 0, 0b011_1110));
        assert_eq!(Weekly::from_cron("0 9 * * sun,7"), weekly(9, 0, 1));
        for other in [
            "*/30 * * * *",
            "0 8,20 * * *",
            "0 8 1 * *",
            "0 8 */2 * *",
            "0 8 1-31 * 1",
            "0 8 * 6 *",
            "nonsense",
        ] {
            assert_eq!(Weekly::from_cron(other), None, "{other}");
        }
        assert_eq!(weekly(8, 5, EVERY_DAY).unwrap().to_cron(), "5 8 * * *");
        assert_eq!(weekly(9, 0, 0b000_1010).unwrap().to_cron(), "0 9 * * 1,3");
    }

    fn at(text: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
    }

    fn local(text: &str) -> DateTime<Local> {
        to_local(at(text)).unwrap()
    }

    fn next(cron: &str, after: &str) -> String {
        Cron::parse(cron)
            .unwrap()
            .next_naive(at(after))
            .unwrap()
            .format("%Y-%m-%d %H:%M")
            .to_string()
    }

    fn change(value: Value) -> Change {
        Change::from_args(&value)
    }

    fn store() -> Store {
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "schedules", "d");
        Store::load(dir.join("schedules.json"))
    }

    #[test]
    fn cron_finds_the_next_time() {
        // 2026-12-21 is a Monday.
        assert_eq!(next("0 8 * * *", "2026-12-21 07:59"), "2026-12-21 08:00");
        assert_eq!(next("0 8 * * *", "2026-12-21 08:00"), "2026-12-22 08:00");
        assert_eq!(next("30 9 * * 1-5", "2026-12-25 10:00"), "2026-12-28 09:30");
        assert_eq!(
            next("0 9 * * mon,Thu", "2026-12-21 10:00"),
            "2026-12-24 09:00"
        );
        assert_eq!(next("0 9 * * 7", "2026-12-21 10:00"), "2026-12-27 09:00");
        assert_eq!(next("*/20 * * * *", "2026-12-21 23:41"), "2026-12-22 00:00");
        assert_eq!(next("0 0 1 jan *", "2026-12-21 10:00"), "2027-01-01 00:00");
        assert_eq!(next("0 12 29 2 *", "2026-12-21 10:00"), "2028-02-29 12:00");
        // Both days restricted: either matches.
        assert_eq!(next("0 9 23 * fri", "2026-12-21 10:00"), "2026-12-23 09:00");
        assert_eq!(next("0 9 23 * fri", "2026-12-23 10:00"), "2026-12-25 09:00");
    }

    #[test]
    fn bad_cron_is_refused() {
        for text in [
            "",
            "8 *",
            "60 8 * * *",
            "0 24 * * *",
            "0 8 * * 8",
            "0 8 5-1 * *",
            "a 8 * * *",
            "*/0 8 * * *",
            "0 8 * * * *",
        ] {
            assert!(Cron::parse(text).is_err(), "{text}");
        }
        let now = local("2026-12-21 10:00");
        assert!(Cron::parse("* * * * *").unwrap().check_gap(now).is_err());
        assert!(Cron::parse("0,2 9 * * *").unwrap().check_gap(now).is_err());
        assert!(Cron::parse("*/5 * * * *").unwrap().check_gap(now).is_ok());
        assert!(Cron::parse("0 8 30 2 *").unwrap().check_gap(now).is_err());
    }

    #[test]
    fn times_read_like_people_say_them() {
        for (cron, text) in [
            ("0 8 * * *", "Every day at 08:00"),
            ("0 8,18 * * *", "Every day at 08:00, 18:00"),
            ("30 9 * * 1-5", "Weekdays at 09:30"),
            ("0 10 * * sat,sun", "Weekends at 10:00"),
            ("0 9 * * mon,wed", "Mon, Wed at 09:00"),
            ("0 9 1 * *", "Monthly on day 1 at 09:00"),
            ("*/30 * * * *", "Every 30 minutes"),
            ("5 * * * *", "Every hour at :05"),
            ("0 */3 * * *", "Every 3 hours at :00"),
            ("*/15 * * * 1-5", "Weekdays, every 15 minutes"),
            ("0 9 1 jan *", "0 9 1 jan *"),
        ] {
            assert_eq!(Cron::parse(cron).unwrap().describe(cron), text);
        }
    }

    #[test]
    fn a_daily_schedule_runs_pauses_and_survives_a_restart() {
        let mut store = store();
        let now = local("2026-12-21 10:00");
        let made = store
            .create(
                change(json!({"title": "Morning report", "prompt": "What changed?", "cron": "0 8 * * *"})),
                now,
            )
            .unwrap();
        assert_eq!(made.next_run, Some(local("2026-12-22 08:00").timestamp()));
        assert!(store.waiting() && store.due(now.timestamp()).is_none());

        // The machine slept for three days: it runs once, then waits for tomorrow.
        let woke = local("2026-12-25 11:00");
        let (due, was_due) = store.due(woke.timestamp()).unwrap();
        let text = due_message(&due, was_due, woke.timestamp());
        assert!(text.starts_with("[Scheduled] Morning report\n"), "{text}");
        assert!(text.contains("runs late") && text.ends_with("What changed?"));
        store.ran(&due.id, woke).unwrap();
        assert!(store.due(woke.timestamp()).is_none());

        let mut store = Store::load(store.path().to_path_buf());
        assert_eq!(
            store.items()[0].next_run,
            Some(local("2026-12-26 08:00").timestamp())
        );

        let paused = store
            .update(&due.id, change(json!({"enabled": false})), woke)
            .unwrap();
        assert!(paused.next_run.is_none() && !store.waiting());
        let later = local("2027-01-05 09:00");
        let resumed = store
            .update(&due.id, change(json!({"enabled": true})), later)
            .unwrap();
        assert_eq!(
            resumed.next_run,
            Some(local("2027-01-06 08:00").timestamp())
        );
        store.delete(&due.id).unwrap();
        assert!(store.items().is_empty() && store.delete(&due.id).is_err());
    }

    #[test]
    fn a_one_time_schedule_runs_once() {
        let mut store = store();
        let now = local("2026-12-21 10:00");
        let args = |at: &str| change(json!({"title": "Call", "prompt": "Remind me", "at": at}));
        assert!(
            store.create(args("2026-12-21T09:00"), now).is_err(),
            "in the past"
        );
        assert!(store.create(args("tomorrow"), now).is_err());
        let made = store.create(args("2026-12-21T10:20"), now).unwrap();
        let then = local("2026-12-21 10:20");
        assert_eq!(store.due(then.timestamp()).unwrap().0.id, made.id);
        store.ran(&made.id, then).unwrap();
        assert!(!store.waiting() && store.due(then.timestamp() + 86_400).is_none());
        // Its time is gone, so switching it on again needs a new one.
        assert!(
            store
                .update(&made.id, change(json!({"enabled": true})), then)
                .is_err()
        );
        let again = change(json!({"enabled": true, "at": "2026-12-22T10:20"}));
        assert!(
            store
                .update(&made.id, again, then)
                .unwrap()
                .next_run
                .is_some()
        );
    }

    #[test]
    fn an_unreadable_file_is_never_overwritten() {
        let store = store();
        std::fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        std::fs::write(store.path(), "{not json").unwrap();
        let mut store = Store::load(store.path().to_path_buf());
        let args = change(json!({"title": "a", "prompt": "b", "cron": "0 8 * * *"}));
        assert!(store.create(args, Local::now()).is_err());
        assert!(store.items().is_empty());
        assert_eq!(std::fs::read_to_string(store.path()).unwrap(), "{not json");
    }
}
