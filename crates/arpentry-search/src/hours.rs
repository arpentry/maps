//! When an entry is open, in a form a page can evaluate against a clock.
//!
//! OpenStreetMap writes opening hours in a grammar of its own, `Mo-Fr 09:00-18:30; Sa
//! 09:00-17:00; PH off`, which mappers spell in many ways. Parsing it is the builder's
//! work, done once; what an archive stores is what the grammar *means*, reduced to the
//! part that can be told from a date and a time of day. A page asks one question of it --
//! open now, and until when -- so the reduction is chosen to answer that exactly and to
//! refuse what it cannot, rather than to keep every construct the grammar has.
//!
//! What it keeps covers 98% of the hours mapped in Switzerland, measured on 2026-09-30:
//! weekdays and the nth of them in a month, months and dates, public holidays, times
//! running past midnight, the three states and the comments. What it leaves out --
//! school holidays, sunrise and sunset, week numbers, years, Easter -- is [`Hours::Text`]:
//! shown as written, and never evaluated.

use crate::codec::{byte, put_text, put_varint, take_text, varint};

/// When an entry is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hours {
    /// A schedule a page can evaluate at any instant.
    Schedule(Schedule),
    /// Hours as written, when they say something a [`Schedule`] cannot hold: shown to the
    /// reader, never evaluated, so the page makes no claim it cannot back.
    Text(String),
}

/// A week's opening hours, as rules applied in order.
///
/// The rules keep the grammar's order and operators rather than being flattened into a
/// timetable, because a month range or the first Saturday of a month does not flatten
/// into one week. Evaluating them is a few lines, which are the page's: it applies them in
/// the order OpenStreetMap's specification gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    /// The time zone the times are written in, as the IANA database names it:
    /// `Europe/Zurich`. `None` when the source did not say, and a page then reads the
    /// times in its own.
    pub zone: Option<String>,
    pub rules: Vec<Rule>,
}

/// One rule: on these days, during these spans, the entry is in this state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub operator: Operator,
    /// The dates the rule applies to, any of them; none is every date.
    pub dates: Vec<Dates>,
    /// The weekdays the rule applies to, any of them; none, with [`holidays`](Self::holidays)
    /// unset, is every day.
    pub weekdays: Vec<Weekdays>,
    /// Whether the rule applies on public holidays, as `PH` or `Sa,Su,PH` say.
    ///
    /// Which days are holidays is not in the archive, so a page takes no day for one: a
    /// rule for holidays alone never applies, and one for `Sa,Su,PH` applies at weekends.
    /// A page that reads this can say that the hours may differ on a holiday.
    pub holidays: bool,
    /// The times of day, in order; a rule that names none spans the whole day.
    pub spans: Vec<Span>,
    pub state: State,
    /// What the mapper wrote in quotes: `"by appointment"`, `"last entry 17:00"`.
    pub comment: Option<String>,
}

/// How a rule combines with the ones before it, as the grammar's separators say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Operator {
    /// `;`: on the days it applies to, this rule replaces what the ones before said.
    Normal = 0,
    /// `,`: adds to what the ones before said, overriding it only where they overlap.
    Additional = 1,
    /// `||`: applies only on a day nothing before it applied to.
    Fallback = 2,
}

/// What a rule says the entry is during its spans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum State {
    Open = 0,
    Closed = 1,
    /// Open or not, the mapper did not know: `unknown`, or a comment standing alone, such
    /// as `"by appointment"`.
    Unknown = 2,
}

/// A run of dates in a year, both ends included: `Dec 24`, `Nov-Mar`, `Dec 24-Jan 06`.
///
/// A run whose end falls before its start wraps round the new year, and a month stands
/// for the whole of it: `Nov-Mar` is November the first to March the thirty-first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dates {
    /// Month and day, from 1: `(12, 24)` is December the twenty-fourth.
    pub start: (u8, u8),
    pub end: (u8, u8),
}

/// Some weekdays, and which of them in a month.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Weekdays {
    /// One bit per day, Monday in the lowest: `0b001_1111` is Monday to Friday.
    pub days: u8,
    /// Which occurrences in the month, or every one when zero. The low five bits are the
    /// first to the fifth from the start of the month, the next five the last to the fifth
    /// last: `Sa[1]` sets bit 0, `Su[-1]` bit 5.
    pub nth: u16,
}

/// A time of day an entry is in a rule's state, in minutes after midnight.
///
/// The end may pass midnight, up to 48:00, since `22:00-02:00` is two hours of the next
/// day, and it lies after the start: a span is never empty or backwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u16,
    pub end: u16,
    /// Whether the end is a guess: `17:00+` is open from five, closing when it closes. The
    /// span still ends at `end`, as the reference implementation reads it.
    pub open_end: bool,
}

impl Operator {
    const ALL: [Self; 3] = [Self::Normal, Self::Additional, Self::Fallback];

    /// What the operator is called in an answer: a wire format, like [`Kind::name`](crate::Kind::name).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Additional => "additional",
            Self::Fallback => "fallback",
        }
    }
}

impl State {
    const ALL: [Self; 3] = [Self::Open, Self::Closed, Self::Unknown];

    /// What the state is called in an answer: a wire format, like [`Kind::name`](crate::Kind::name).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Unknown => "unknown",
        }
    }
}

// A rule leads with one byte of flags: the operator in bits 0-1, the state in bits 2-3,
// holidays in bit 4 and a comment in bit 5.
const HOLIDAYS: u8 = 1 << 4;
const COMMENT: u8 = 1 << 5;

impl Schedule {
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        put_text(out, self.zone.as_deref().unwrap_or(""));
        put_varint(out, self.rules.len() as u64);
        for rule in &self.rules {
            let mut flags = rule.operator as u8 | (rule.state as u8) << 2;
            if rule.holidays {
                flags |= HOLIDAYS;
            }
            if rule.comment.is_some() {
                flags |= COMMENT;
            }
            out.push(flags);
            put_varint(out, rule.dates.len() as u64);
            for dates in &rule.dates {
                out.extend_from_slice(&[dates.start.0, dates.start.1, dates.end.0, dates.end.1]);
            }
            put_varint(out, rule.weekdays.len() as u64);
            for weekdays in &rule.weekdays {
                out.push(weekdays.days);
                put_varint(out, u64::from(weekdays.nth));
            }
            put_varint(out, rule.spans.len() as u64);
            for span in &rule.spans {
                put_varint(out, u64::from(span.start));
                put_varint(out, u64::from(span.end) << 1 | u64::from(span.open_end));
            }
            if let Some(comment) = &rule.comment {
                put_text(out, comment);
            }
        }
    }

    /// The schedule `encode` wrote, or `None` for bytes that are not one.
    ///
    /// An operator or a state this version does not know makes the whole schedule
    /// unreadable rather than guessed at: a page that said *open* on a misread rule would
    /// be wrong in the one way that matters.
    pub(crate) fn decode(bytes: &mut &[u8]) -> Option<Self> {
        let zone = take_text(bytes)?;
        let count = varint(bytes)?;
        let mut rules = Vec::with_capacity(count.min(64) as usize);
        for _ in 0..count {
            let flags = byte(bytes)?;
            let operator = *Operator::ALL.get(usize::from(flags & 0b11))?;
            let state = *State::ALL.get(usize::from(flags >> 2 & 0b11))?;
            let dates = (0..varint(bytes)?)
                .map(|_| {
                    let (run, rest) = bytes.split_first_chunk::<4>()?;
                    *bytes = rest;
                    Some(Dates {
                        start: (run[0], run[1]),
                        end: (run[2], run[3]),
                    })
                })
                .collect::<Option<_>>()?;
            let weekdays = (0..varint(bytes)?)
                .map(|_| {
                    Some(Weekdays {
                        days: byte(bytes)?,
                        nth: u16::try_from(varint(bytes)?).ok()?,
                    })
                })
                .collect::<Option<_>>()?;
            let spans = (0..varint(bytes)?)
                .map(|_| {
                    let start = u16::try_from(varint(bytes)?).ok()?;
                    let end = varint(bytes)?;
                    Some(Span {
                        start,
                        end: u16::try_from(end >> 1).ok()?,
                        open_end: end & 1 == 1,
                    })
                })
                .collect::<Option<_>>()?;
            let comment = if flags & COMMENT == 0 {
                None
            } else {
                Some(take_text(bytes)?.to_owned())
            };
            rules.push(Rule {
                operator,
                dates,
                weekdays,
                holidays: flags & HOLIDAYS != 0,
                spans,
                state,
                comment,
            });
        }
        Some(Self {
            zone: (!zone.is_empty()).then(|| zone.to_owned()),
            rules,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schedule_survives_its_bytes() {
        let schedule = Schedule {
            zone: Some("Europe/Zurich".to_owned()),
            rules: vec![
                Rule {
                    operator: Operator::Normal,
                    dates: vec![Dates {
                        start: (11, 1),
                        end: (3, 31),
                    }],
                    weekdays: vec![Weekdays {
                        days: 0b001_1111,
                        nth: 0,
                    }],
                    holidays: false,
                    spans: vec![
                        Span {
                            start: 9 * 60,
                            end: 12 * 60,
                            open_end: false,
                        },
                        Span {
                            start: 22 * 60,
                            end: 26 * 60,
                            open_end: true,
                        },
                    ],
                    state: State::Open,
                    comment: None,
                },
                Rule {
                    operator: Operator::Fallback,
                    dates: Vec::new(),
                    weekdays: vec![Weekdays {
                        days: 0b010_0000,
                        nth: 1,
                    }],
                    holidays: true,
                    spans: Vec::new(),
                    state: State::Unknown,
                    comment: Some("sur rendez-vous".to_owned()),
                },
            ],
        };
        let mut out = Vec::new();
        schedule.encode(&mut out);
        let mut read = out.as_slice();
        assert_eq!(Schedule::decode(&mut read), Some(schedule));
        assert!(read.is_empty());
    }

    #[test]
    fn a_state_from_a_later_version_makes_the_schedule_unreadable() {
        let mut out = Vec::new();
        put_text(&mut out, "");
        put_varint(&mut out, 1);
        out.push(3 << 2);
        assert_eq!(Schedule::decode(&mut out.as_slice()), None);
    }
}
