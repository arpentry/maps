//! What an import did.

use std::collections::BTreeMap;
use std::fmt;

/// What an import wrote, and what it left out.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ImportSummary {
    /// Each collection written, with the number of features it holds, in the order they
    /// were published.
    pub collections: Vec<(String, u64)>,
    /// What was left out, by reason, with how many of each.
    pub skipped: BTreeMap<&'static str, u64>,
}

impl ImportSummary {
    pub(crate) fn skip(&mut self, reason: &'static str, count: u64) {
        if count > 0 {
            *self.skipped.entry(reason).or_default() += count;
        }
    }
}

/// One line, as the command line prints it.
impl fmt::Display for ImportSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let written: Vec<String> = self
            .collections
            .iter()
            .map(|(name, count)| format!("{name} ({count})"))
            .collect();
        write!(formatter, "wrote {}", written.join(", "))?;
        if !self.skipped.is_empty() {
            let skipped: Vec<String> = self
                .skipped
                .iter()
                .map(|(reason, count)| format!("{count} {reason}"))
                .collect();
            write!(formatter, "; left out {}", skipped.join(", "))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_as_one_line() {
        let mut summary = ImportSummary {
            collections: vec![("osm.points".into(), 3), ("osm.lines".into(), 2)],
            ..ImportSummary::default()
        };
        summary.skip("ways that reference a missing node", 1);
        summary.skip("never", 0);
        assert_eq!(
            summary.to_string(),
            "wrote osm.points (3), osm.lines (2); left out 1 ways that reference a missing node"
        );
    }
}
