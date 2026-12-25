use schemars::JsonSchema;
use serde::Serialize;

use super::scan::{Scanner, arguments, blank_line, tex_space};
use super::sync::Found;
use super::{SourceDocument, TextRange, is, span};

#[derive(Serialize, JsonSchema)]
pub(crate) struct Fold {
    pub(crate) line: u32,
    pub(crate) end: u32,
    pub(crate) hidden: TextRange,
}

impl SourceDocument {
    pub(crate) fn folds(&self) -> Vec<Fold> {
        let units = &self.text.units;
        let mut found = Found::default();
        Scanner::whole(units, &mut found);
        let line = |offset: usize| self.text.line_of(offset);
        let blank = |line: u32| blank_line(self.text.line(line as usize - 1));
        let mut folds = Vec::new();
        let mut add = |line: u32, mut end: u32| {
            while end > line && blank(end) {
                end -= 1;
            }
            if end > line {
                let start = self.text.bounds(line as usize - 1).next;
                folds.push(Fold {
                    line,
                    end,
                    hidden: span(start, self.text.bounds(end as usize - 1).next - start),
                });
            }
        };
        for (name, open, close) in &found.environments {
            if name != "document" {
                add(line(*open), line(*close) - 1);
            }
        }
        let headings: Vec<_> = found
            .headings
            .iter()
            .filter(|&&(_, name_end, _)| {
                let next = units[name_end..].iter().find(|&&u| !tex_space(u));
                next.is_some_and(|&u| is(u, '{') || is(u, '[') || is(u, '*'))
                    || arguments(units, name_end, |_, _| {}).1
            })
            .collect();
        let mut ends = found.environments.iter();
        let end = ends.rfind(|(name, ..)| name == "document");
        let last = end.map_or(self.line_count(), |&(.., end)| line(end) - 1);
        for (i, &&(start, _, depth)) in headings.iter().enumerate() {
            let next = headings[i + 1..].iter().find(|heading| heading.2 <= depth);
            let end = next.map_or(last, |&&(next, _, _)| line(next) - 1);
            add(line(start), end.min(last.max(line(start))));
        }
        let mut lines: Vec<u32> = found
            .comments
            .iter()
            .filter(|&&at| blank_line(&units[self.text.around(at).start..at]))
            .map(|&at| line(at))
            .collect();
        lines.dedup();
        for run in lines.chunk_by(|a, b| b - a == 1) {
            add(run[0], run[run.len() - 1]);
        }
        folds.sort_by_key(|fold| (fold.line, std::cmp::Reverse(fold.end)));
        folds.dedup_by_key(|fold| fold.line);
        folds
    }
}
