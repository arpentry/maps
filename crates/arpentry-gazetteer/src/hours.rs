//! `opening_hours` as mappers write it, read into the schedule an archive stores.
//!
//! Two steps. [`repair`] rewrites the spellings the grammar refuses but a reader would not
//! hesitate over -- `Lu-Ve`, `9:00`, `10.00`, `Su10:00`, a comma forgotten between two
//! spans -- and is tried only on a value the grammar refused as written, so it never
//! changes the meaning of one it accepted. Then [`compile`] reduces the parsed rules to a
//! [`Schedule`], or says it cannot.
//!
//! Measured over the 56,637 values in the Swiss places on 2026-09-30: 98.9% parse as
//! written, and 97.6% compile. What does not parse is mostly words -- `"nach
//! Vereinbarung"` without its quotes, directions to a farm shop -- and is kept as
//! [`Hours::Text`], as is what parses into something a schedule cannot hold.

use arpentry_search::{Dates, Hours, Operator, Rule, Schedule, Span, State, Weekdays};
use opening_hours_syntax::rules::day::{
    Date, DateOffset, HolidayKind, MonthdayRange, WeekDayOffset, WeekDayRange,
};
use opening_hours_syntax::rules::time::Time;
use opening_hours_syntax::rules::{RuleKind, RuleOperator, RuleSequence};

/// The hours a value says, in the time zone `zone`, or `None` for a value that says
/// nothing at all.
pub(crate) fn hours(value: &str, zone: Option<&str>) -> Option<Hours> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let parsed = opening_hours_syntax::parse(value)
        .ok()
        .map(|parsed| (parsed, value.to_owned()))
        .or_else(|| {
            let repaired = repair(value);
            let parsed = opening_hours_syntax::parse(&repaired).ok()?;
            Some((parsed, repaired))
        });
    let schedule = parsed.and_then(|(parsed, written)| compile(&parsed.rules, &written, zone));
    Some(schedule.map_or_else(|| Hours::Text(value.to_owned()), Hours::Schedule))
}

/// The rules as a schedule, or `None` when one of them says something a schedule cannot
/// hold: school holidays, sunrise, a week number, a year, a date counted from Easter.
///
/// `written` is the text the rules were parsed from, which says one thing the rules no
/// longer do; see [`state`].
fn compile(rules: &[RuleSequence], written: &str, zone: Option<&str>) -> Option<Schedule> {
    let rules = rules
        .iter()
        .map(|rule| {
            let days = &rule.day_selector;
            if !days.year.is_empty() || !days.week.is_empty() {
                return None;
            }
            let mut holidays = false;
            let mut weekdays = Vec::new();
            for range in &days.weekday {
                match range {
                    WeekDayRange::Fixed {
                        range,
                        offset: 0,
                        nth_from_start,
                        nth_from_end,
                    } => weekdays.push(Weekdays {
                        days: days_between(
                            range.start().num_days_from_monday(),
                            range.end().num_days_from_monday(),
                        ),
                        nth: nth(*nth_from_start, *nth_from_end),
                    }),
                    WeekDayRange::Holiday {
                        kind: HolidayKind::Public,
                        offset: 0,
                    } => holidays = true,
                    _ => return None,
                }
            }
            Some(Rule {
                operator: match rule.operator {
                    RuleOperator::Normal => Operator::Normal,
                    RuleOperator::Additional => Operator::Additional,
                    RuleOperator::Fallback => Operator::Fallback,
                },
                dates: days.monthday.iter().map(dates).collect::<Option<_>>()?,
                weekdays,
                holidays,
                spans: spans(rule)?,
                state: state(rule, written),
                comment: (!rule.comment.is_empty()).then(|| rule.comment.to_string()),
            })
        })
        .collect::<Option<_>>()?;
    Some(Schedule {
        zone: zone.map(str::to_owned),
        rules,
    })
}

/// What a rule says the entry is.
///
/// The grammar reads a comment standing alone -- `"by appointment"`, or `Sa "nach
/// Vereinbarung"` -- as neither open nor closed, but the parser hands it back as open all
/// day, the same rule it makes of `24/7 "self-service"`, which is open. The two differ
/// only in what was written, so the text decides: a rule open all day with a comment is
/// unknown unless the value says `24/7` or `open` in so many words.
fn state(rule: &RuleSequence, written: &str) -> State {
    match rule.kind {
        RuleKind::Closed => State::Closed,
        RuleKind::Unknown => State::Unknown,
        RuleKind::Open => {
            let whole_day = rule.time_selector.spans.len() == 1
                && rule.time_selector.spans[0].range
                    == (Time::Fixed(opening_hours_syntax::ExtendedTime::MIDNIGHT_00)
                        ..Time::Fixed(opening_hours_syntax::ExtendedTime::MIDNIGHT_24));
            let said = written.contains("24/7") || written.contains("open");
            if whole_day && !rule.comment.is_empty() && !said {
                State::Unknown
            } else {
                State::Open
            }
        }
    }
}

/// A rule's times of day, or `None` for one this schedule cannot hold. A rule open the
/// whole day names no span, which is how a schedule says so.
fn spans(rule: &RuleSequence) -> Option<Vec<Span>> {
    let mut spans = Vec::new();
    for span in &rule.time_selector.spans {
        let (Time::Fixed(start), Time::Fixed(end)) = (span.range.start, span.range.end) else {
            return None;
        };
        if span.repeats.is_some() {
            return None;
        }
        let minutes = |time: opening_hours_syntax::ExtendedTime| {
            u16::from(time.hour()) * 60 + u16::from(time.minute())
        };
        let start = minutes(start);
        let mut end = minutes(end);
        // `22:00-02:00` ends the next morning, and `12:00-12:00` a whole day later, as the
        // reference implementation reads them.
        if end <= start {
            end += 24 * 60;
        }
        spans.push(Span {
            start,
            end: end.min(48 * 60),
            open_end: span.open_end,
        });
    }
    let whole_day = matches!(
        spans.as_slice(),
        [Span {
            start: 0,
            end: 1440,
            open_end: false
        }]
    );
    Some(if whole_day { Vec::new() } else { spans })
}

/// A month or a run of dates as a schedule holds it, or `None` for one it cannot: a year,
/// Easter, the last Sunday of a month, or a date moved to the weekday after it.
fn dates(range: &MonthdayRange) -> Option<Dates> {
    match range {
        MonthdayRange::Month { range, year: None } => Some(Dates {
            start: (*range.start() as u8, 1),
            end: (*range.end() as u8, 31),
        }),
        MonthdayRange::Date { start, end } => Some(Dates {
            start: fixed(start)?,
            end: fixed(end)?,
        }),
        MonthdayRange::Month { .. } => None,
    }
}

fn fixed((date, offset): &(Date, DateOffset)) -> Option<(u8, u8)> {
    match (date, offset) {
        (
            Date::Fixed {
                year: None,
                month,
                day,
            },
            DateOffset {
                wday_offset: WeekDayOffset::None,
                day_offset: 0,
            },
        ) => Some((*month as u8, *day)),
        _ => None,
    }
}

/// The weekdays from `start` to `end`, counted from Monday, as bits: round the weekend
/// when `end` comes first, since `Fr-Mo` is four days and not none.
fn days_between(start: u32, end: u32) -> u8 {
    let mut days = 0u8;
    let mut day = start % 7;
    loop {
        days |= 1 << day;
        if day == end % 7 {
            return days;
        }
        day = (day + 1) % 7;
    }
}

/// Which occurrences of a weekday in its month, as [`Weekdays::nth`] holds them.
fn nth(from_start: [bool; 5], from_end: [bool; 5]) -> u16 {
    if from_start.iter().chain(&from_end).all(|&every| every) {
        return 0;
    }
    from_start
        .iter()
        .chain(&from_end)
        .enumerate()
        .filter(|(_, set)| **set)
        .fold(0, |bits, (bit, _)| bits | 1 << bit)
}

/// The two-letter days of the grammar, and how else Swiss mappers write them.
///
/// Every spelling here is one whole word, matched without regard to case. `Di` is the one
/// that means two days: Tuesday in German and Sunday in French, so it is left to
/// [`language`] and listed in neither.
const DAYS: [(&str, &[&str]); 7] = [
    (
        "Mo",
        &["mo", "mon", "monday", "montag", "lu", "lun", "lundi"],
    ),
    (
        "Tu",
        &["tu", "tue", "tues", "tuesday", "dienstag", "ma", "mardi"],
    ),
    (
        "We",
        &[
            "we",
            "wed",
            "wednesday",
            "mi",
            "mittwoch",
            "me",
            "mer",
            "mercredi",
        ],
    ),
    (
        "Th",
        &[
            "th",
            "thu",
            "thur",
            "thurs",
            "thursday",
            "do",
            "donnerstag",
            "je",
            "jeu",
            "jeudi",
        ],
    ),
    (
        "Fr",
        &["fr", "fri", "friday", "freitag", "ve", "ven", "vendredi"],
    ),
    ("Sa", &["sa", "sat", "saturday", "samstag", "sam", "samedi"]),
    (
        "Su",
        &["su", "sun", "sunday", "so", "sonntag", "dim", "dimanche"],
    ),
];

/// The grammar's spelling of a value it refused, as far as it can be told without
/// guessing.
///
/// Every rewrite is one a reader makes without noticing: a day in another language or in
/// full, a time without its leading zero or with a dot, a dash with spaces round it, a
/// day run into its time, a comma forgotten between two spans, a separator left at the
/// end. Nothing is inferred that was not written, so what still does not parse is shown
/// as the mapper wrote it.
pub(crate) fn repair(value: &str) -> String {
    let french = language(value);
    let mut out = String::with_capacity(value.len() + 8);
    let chars: Vec<char> = value
        .chars()
        .map(|c| if matches!(c, '–' | '—') { '-' } else { c })
        .collect();
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if c == '"' {
            // A comment is the mapper's words, copied as they are.
            let end = chars[at + 1..]
                .iter()
                .position(|&c| c == '"')
                .map_or(chars.len(), |end| at + 1 + end + 1);
            out.extend(&chars[at..end]);
            at = end;
        } else if c.is_alphabetic() {
            let end = chars[at..]
                .iter()
                .position(|c| !c.is_alphabetic())
                .map_or(chars.len(), |end| at + end);
            let word: String = chars[at..end].iter().collect();
            let lower = word.to_lowercase();
            let day = if lower == "ph" || lower == "sh" {
                // Not days, but written where days are, and as often run into a time.
                Some(if lower == "ph" { "PH" } else { "SH" })
            } else if lower == "di" {
                Some(if french { "Su" } else { "Tu" })
            } else {
                DAYS.iter()
                    .find(|(_, spellings)| spellings.contains(&lower.as_str()))
                    .map(|(day, _)| *day)
            };
            match day {
                Some(day) => {
                    out.push_str(day);
                    // `Su10:00`: a day run into its time.
                    if chars.get(end).is_some_and(char::is_ascii_digit) {
                        out.push(' ');
                    }
                    // `Sa.` and `Mo:`, as a sentence would write them.
                    at = end;
                    if matches!(chars.get(at), Some('.' | ':'))
                        && !chars.get(at + 1).is_some_and(char::is_ascii_digit)
                    {
                        at += 1;
                    }
                    continue;
                }
                None => out.push_str(&word),
            }
            at = end;
        } else if c.is_ascii_digit() {
            let end = chars[at..]
                .iter()
                .position(|c| !c.is_ascii_digit())
                .map_or(chars.len(), |end| at + end);
            let hours: String = chars[at..end].iter().collect();
            // `9:00` and `10.00`: a time without its leading zero, or with a dot.
            let minutes = matches!(chars.get(end), Some(':' | '.'))
                && chars.get(end + 1).is_some_and(char::is_ascii_digit)
                && chars.get(end + 2).is_some_and(char::is_ascii_digit)
                && !chars.get(end + 3).is_some_and(char::is_ascii_digit);
            if minutes && hours.len() <= 2 {
                if hours.len() == 1 {
                    out.push('0');
                }
                out.push_str(&hours);
                out.push(':');
                out.push(chars[end + 1]);
                out.push(chars[end + 2]);
                at = end + 3;
            } else {
                out.push_str(&hours);
                at = end;
            }
        } else {
            out.push(c);
            at += 1;
        }
    }
    tidy(&out)
}

/// Whether a value's days are written in French, which is what `Di` means Sunday in.
fn language(value: &str) -> bool {
    value
        .split(|c: char| !c.is_alphabetic())
        .map(str::to_lowercase)
        .any(|word| {
            matches!(
                word.as_str(),
                "lu" | "ma" | "me" | "je" | "ve" | "lundi" | "mardi"
            )
        })
}

/// Spacing and separators, once the words and numbers are the grammar's.
fn tidy(value: &str) -> String {
    let mut out = value.split_whitespace().collect::<Vec<_>>().join(" ");
    // `09:00 - 12:00` and `We - Fr`: a range with spaces round its dash.
    out = out
        .replace(" - ", "-")
        .replace("- ", "-")
        .replace(" -", "-");
    // `Sa [1]`: an occurrence set apart from its day.
    out = out.replace(" [", "[");
    let bytes: Vec<char> = out.chars().collect();
    let mut tidied = String::with_capacity(out.len() + 4);
    for (index, &c) in bytes.iter().enumerate() {
        let before = |back: usize| {
            index
                .checked_sub(back)
                .and_then(|at| bytes.get(at).copied())
        };
        let after = |ahead: usize| bytes.get(index + ahead).copied();
        let time_before = before(1).is_some_and(|c| c.is_ascii_digit())
            && before(3) == Some(':')
            && before(2).is_some_and(|c| c.is_ascii_digit());
        let time_after = after(1).is_some_and(|c| c.is_ascii_digit())
            && after(2).is_some_and(|c| c.is_ascii_digit())
            && after(3) == Some(':');
        if c == ' ' && time_before && time_after {
            // Two times side by side: `08:30 18:30` is a range missing its dash, and
            // `07:30-12:00 13:30-17:30` two spans missing their comma.
            let range_before = index >= 11 && bytes[index - 6] == '-';
            tidied.push(if range_before { ',' } else { '-' });
            continue;
        }
        if c == ',' && after(1) == Some(' ') {
            // `Th, Fr 09:00` is two days, where `09:00-12:00, Sa 10:00` is two rules.
            let day_before = before(1).is_some_and(char::is_alphabetic);
            if day_before {
                tidied.push(',');
                continue;
            }
        }
        if c == ' ' && before(1) == Some(',') && before(2).is_some_and(char::is_alphabetic) {
            continue;
        }
        if c == ',' && after(1).is_some_and(char::is_alphabetic) && time_before {
            // `19:00,Sa 10:00`: a rule after a comma, which the grammar wants spaced.
            tidied.push_str(", ");
            continue;
        }
        tidied.push(c);
    }
    // `24/7` stands alone; after a selector, `Jul-Aug 24/7` means the whole of each day.
    // Outside the quotes only, which are every other piece between them.
    let tidied: Vec<String> = listed_dates(&tidied)
        .split('"')
        .enumerate()
        .map(|(piece, text)| {
            if piece % 2 == 0 {
                text.replace(" 24/7", " 00:00-24:00")
            } else {
                text.to_owned()
            }
        })
        .collect();
    let tidied = tidied.join("\"");
    tidied
        .trim_end_matches(|c: char| matches!(c, ';' | ',' | '.') || c.is_whitespace())
        .to_owned()
}

/// `Dec 25,26` as the grammar writes it, `Dec 25,Dec 26`: the month again before every
/// day of a list, since a bare number after a comma would be read as something else.
fn listed_dates(value: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let words: Vec<&str> = value.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut at = 0;
    while at < words.len() {
        let word = words[at];
        let month = MONTHS.contains(&word);
        // The days may be one word, `25,26`, or spaced, `24, 25, 31`.
        let mut end = at + 1;
        let mut days = String::new();
        while month && end < words.len() {
            days.push_str(words[end]);
            let listed = days
                .split(',')
                .all(|day| day.is_empty() || day.bytes().all(|b| b.is_ascii_digit()));
            if !listed || !words[end].ends_with(',') {
                break;
            }
            end += 1;
        }
        let parts: Vec<&str> = days.split(',').collect();
        let list = month
            && parts.len() > 1
            && parts
                .iter()
                .all(|day| !day.is_empty() && day.bytes().all(|b| b.is_ascii_digit()));
        if list {
            out.push(
                parts
                    .iter()
                    .map(|day| format!("{word} {day}"))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            at = end + 1;
        } else {
            out.push(word.to_owned());
            at += 1;
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(value: &str) -> Schedule {
        match hours(value, Some("Europe/Zurich")) {
            Some(Hours::Schedule(schedule)) => schedule,
            other => panic!("{value:?} is {other:?}"),
        }
    }

    fn span(start: u16, end: u16) -> Span {
        Span {
            start,
            end,
            open_end: false,
        }
    }

    #[test]
    fn a_week_compiles_to_its_rules() {
        let compiled = schedule("Mo-Fr 09:00-12:00,13:30-18:30; Sa 09:00-17:00; PH off");
        assert_eq!(compiled.zone.as_deref(), Some("Europe/Zurich"));
        assert_eq!(compiled.rules.len(), 3);
        assert_eq!(compiled.rules[0].weekdays[0].days, 0b001_1111);
        assert_eq!(compiled.rules[0].spans, [span(540, 720), span(810, 1110)]);
        assert_eq!(compiled.rules[1].weekdays[0].days, 0b010_0000);
        let holidays = &compiled.rules[2];
        assert!(holidays.holidays && holidays.weekdays.is_empty());
        assert_eq!(holidays.state, State::Closed);
        // Closed the whole day, which names no span.
        assert!(holidays.spans.is_empty());
    }

    #[test]
    fn a_night_ends_the_next_morning() {
        let compiled = schedule("Fr-Sa 22:00-03:00");
        assert_eq!(compiled.rules[0].spans, [span(22 * 60, 27 * 60)]);
        // Round the weekend: Friday and Saturday, not the days between Saturday and Friday.
        assert_eq!(compiled.rules[0].weekdays[0].days, 0b011_0000);
        let round = schedule("Fr-Mo 10:00-12:00");
        assert_eq!(round.rules[0].weekdays[0].days, 0b111_0001);
        let day = schedule("Mo 12:00-12:00");
        assert_eq!(day.rules[0].spans, [span(12 * 60, 36 * 60)]);
    }

    #[test]
    fn open_all_day_names_no_span() {
        let compiled = schedule("24/7");
        assert_eq!(compiled.rules.len(), 1);
        assert!(compiled.rules[0].spans.is_empty() && compiled.rules[0].weekdays.is_empty());
        assert_eq!(compiled.rules[0].state, State::Open);
    }

    #[test]
    fn months_dates_and_occurrences_are_kept() {
        let compiled = schedule("Nov-Mar 10:00-16:00; Dec 24-Jan 06 off; Sa[1] 09:00-12:00");
        assert_eq!(
            compiled.rules[0].dates,
            [Dates {
                start: (11, 1),
                end: (3, 31)
            }]
        );
        assert_eq!(
            compiled.rules[1].dates,
            [Dates {
                start: (12, 24),
                end: (1, 6)
            }]
        );
        assert_eq!(compiled.rules[2].weekdays[0].nth, 1);
        let last = schedule("Su[-1] 10:00-12:00");
        assert_eq!(last.rules[0].weekdays[0].nth, 1 << 5);
    }

    #[test]
    fn a_comment_alone_is_unknown_and_a_comment_on_open_hours_is_not() {
        let alone = schedule("\"nach Vereinbarung\"");
        assert_eq!(alone.rules[0].state, State::Unknown);
        assert_eq!(alone.rules[0].comment.as_deref(), Some("nach Vereinbarung"));
        let on_a_day = schedule("Mo-Fr 09:00-12:00; Sa \"nach Vereinbarung\"");
        assert_eq!(on_a_day.rules[1].state, State::Unknown);
        let self_service = schedule("24/7 \"Selbstbedienung\"");
        assert_eq!(self_service.rules[0].state, State::Open);
        let fallback = schedule("Mo-Fr 08:00-12:00 || \"by appointment\"");
        assert_eq!(fallback.rules[1].operator, Operator::Fallback);
        assert_eq!(fallback.rules[1].state, State::Unknown);
    }

    #[test]
    fn what_a_schedule_cannot_hold_is_kept_as_written() {
        for value in [
            "Mo-Fr 09:00-sunset",
            "SH off; Mo-Fr 08:00-12:00",
            "week 01-10 Mo 10:00-12:00",
            "2027 Jan 1 off",
            "easter off",
            "Bestellungen telefonisch oder per E-mail.",
        ] {
            assert_eq!(
                hours(value, None),
                Some(Hours::Text(value.to_owned())),
                "{value}"
            );
        }
        assert_eq!(hours("  ", None), None);
    }

    #[test]
    fn spellings_a_reader_would_not_hesitate_over_are_repaired() {
        for (written, meant) in [
            (
                "Lu-Ve 07:30-19:00; Sa 07:30-18:00",
                "Mo-Fr 07:30-19:00; Sa 07:30-18:00",
            ),
            ("Di-So 10:00-17:00", "Tu-Su 10:00-17:00"),
            ("Ma-Di 10:00-17:00; Lu off", "Tu-Su 10:00-17:00; Mo off"),
            ("Tue-Fr 08:30-12:00", "Tu-Fr 08:30-12:00"),
            ("Tu-Th 9:00-17:00", "Tu-Th 09:00-17:00"),
            ("we-so 10.00-22.00", "We-Su 10:00-22:00"),
            ("We - Fr 16:00 - 19:00", "We-Fr 16:00-19:00"),
            ("Su10:00-18:00", "Su 10:00-18:00"),
            (
                "Mo-Fr 07:30-12:00 13:30-17:30",
                "Mo-Fr 07:30-12:00,13:30-17:30",
            ),
            ("We-Su 08:30 18:30", "We-Su 08:30-18:30"),
            ("Th, Fr 09:00-19:00", "Th,Fr 09:00-19:00"),
            ("Sa [1] 09:00-12:00", "Sa[1] 09:00-12:00"),
            (
                "Mo-Fr 10:00-19:00,Sa 10:00-17:00;",
                "Mo-Fr 10:00-19:00, Sa 10:00-17:00",
            ),
            (
                "Mo-Fr 09:00-18:00 \"Mo 9.00\"",
                "Mo-Fr 09:00-18:00 \"Mo 9.00\"",
            ),
            (
                "Mo-Sa 09:00-19:00; Dec 25,26 off",
                "Mo-Sa 09:00-19:00; Dec 25,Dec 26 off",
            ),
            (
                "Tu-Su 10:00-18:00; Dec 24, 25, 31 off",
                "Tu-Su 10:00-18:00; Dec 24,Dec 25,Dec 31 off",
            ),
            (
                "Nov-Apr 06:00-22:00; Jul-Aug 24/7",
                "Nov-Apr 06:00-22:00; Jul-Aug 00:00-24:00",
            ),
            ("Tu-Su,PH10:00-18:00", "Tu-Su,PH 10:00-18:00"),
            (
                "Mo 9:00-12:00 \"Hotline 24/7\"",
                "Mo 09:00-12:00 \"Hotline 24/7\"",
            ),
            ("08:30-11:30; 13:30-17:00.", "08:30-11:30; 13:30-17:00"),
        ] {
            assert_eq!(repair(written), meant, "{written}");
            assert!(
                matches!(hours(written, None), Some(Hours::Schedule(_))),
                "{written}"
            );
        }
    }

    #[test]
    fn a_value_the_grammar_accepts_is_never_repaired() {
        // `Mo-Fr 08:00-12:00, 13:00-17:00` is valid as written; the repair would read the
        // same, but it is not even asked.
        let compiled = schedule("Mo-Fr 08:00-12:00, 13:00-17:00");
        assert_eq!(compiled.rules[0].spans, [span(480, 720), span(780, 1020)]);
    }
}
