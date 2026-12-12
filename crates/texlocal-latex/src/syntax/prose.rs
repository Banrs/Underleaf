use std::ops::Range;

use super::scan::{Visit, arguments, environment_name};
use super::{Checker, SourceDocument, Text, TextRange, catalog::CATALOG, clamp, span};

impl SourceDocument {
    pub(crate) fn words(&mut self, selection: TextRange) -> usize {
        let (start, end) = clamp(selection, self.text.len()).bounds();
        let skipped = self.code_ranges(selection, Checker::WritingTools);
        let units = &self.text.units;
        Prose { units, skipped }.words(start..end)
    }

    pub(crate) fn code_ranges(&mut self, selection: TextRange, checker: Checker) -> Vec<TextRange> {
        let (start, end) = clamp(selection, self.text.len()).bounds();
        let (text, mut point) = (&self.text, self.scans.resume(&self.text, start, end));
        let mut reading = Reading::new(text, end, point.names, checker);
        let run = point.run.map(|(from, to)| span(from, to - from));
        reading.ranges.extend(run);
        let others = |range| reading.others.push(range);
        reading.names.resume(text, end, others);
        point
            .scanner
            .run(&text.units[..end], end, &[], &mut reading);
        let mut ranges = reading.ranges;
        ranges.extend(reading.others);
        let (start, end) = (start as u32, end as u32);
        ranges.retain(|r| {
            let range_end = r.start.saturating_add(r.length);
            if start == end {
                r.start <= start && start < range_end
            } else {
                r.start < end && range_end > start
            }
        });
        merged(ranges)
    }
}

fn merged(mut ranges: Vec<TextRange>) -> Vec<TextRange> {
    ranges.sort_unstable_by_key(|r| (r.start, r.start.saturating_add(r.length)));
    ranges.into_iter().fold(Vec::new(), |mut merged, range| {
        merge_range(&mut merged, range);
        merged
    })
}

fn merge_range(ranges: &mut Vec<TextRange>, range: TextRange) {
    if let Some(last) = ranges
        .last_mut()
        .filter(|last| range.start <= last.start + last.length)
    {
        last.length = last.length.max(range.start + range.length - last.start);
    } else {
        ranges.push(range);
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Names {
    from: Option<(usize, u8)>,
    parsed_until: usize,
}

impl Names {
    pub(crate) fn command(
        &mut self,
        text: &Text,
        (name, command_start, name_end): (&str, usize, usize),
        end: usize,
        found: impl FnMut(TextRange),
    ) {
        if command_start < self.parsed_until {
            return;
        }
        let count = match name {
            _ if crate::facts::is_import(name) => 2,
            "begin" => match environment_name(&text.units[..end], name_end) {
                Some((env, _)) => match String::from_utf16_lossy(env).trim() {
                    "tabularx" | "tabular*" => 3,
                    "tabular" | "longtable" | "array" => 2,
                    _ => 1,
                },
                None => 1,
            },
            _ if CATALOG.takes_names(name) => 1,
            _ => return,
        };
        self.from = Some((name_end, count));
        self.resume(text, end, found);
    }

    pub(crate) fn resume(&mut self, text: &Text, end: usize, mut found: impl FnMut(TextRange)) {
        if let Some((mut from, count)) = self.from {
            let units = &text.units[..end];
            for _ in 0..count {
                let (stop, closed) = arguments(units, from, |r, _| found(span(r.start, r.len())));
                self.parsed_until = stop;
                if !closed {
                    break;
                }
                from = stop;
            }
        }
    }
}

pub(crate) struct Reading<'a> {
    text: &'a Text,
    end: usize,
    ranges: Vec<TextRange>,
    others: Vec<TextRange>,
    names: Names,
    comments: bool,
}

impl<'a> Reading<'a> {
    fn new(text: &'a Text, end: usize, names: Names, checker: Checker) -> Self {
        Self {
            text,
            end,
            ranges: Vec::new(),
            others: Vec::new(),
            names,
            comments: checker == Checker::WritingTools,
        }
    }

    pub(crate) fn whole(text: &'a Text) -> Self {
        let checker = Checker::WritingTools;
        Self::new(text, text.units.len(), Names::default(), checker)
    }

    pub(crate) fn prose(self) -> Prose<'a> {
        let mut skipped = self.ranges;
        skipped.extend(self.others);
        Prose {
            units: &self.text.units,
            skipped: merged(skipped),
        }
    }
}

impl Visit for Reading<'_> {
    fn range(&mut self, from: usize, to: usize) {
        merge_range(&mut self.ranges, span(from, to - from));
    }

    fn comment(&mut self, from: usize, to: usize) {
        if self.comments {
            self.others.push(span(from, to - from));
        }
    }

    fn command(&mut self, name: &str, command_start: usize, name_end: usize) {
        self.others
            .push(span(command_start, name_end - command_start));
        let command = (name, command_start, name_end);
        let others = |range| self.others.push(range);
        self.names.command(self.text, command, self.end, others);
    }
}

pub(crate) struct Prose<'a> {
    units: &'a [u16],
    skipped: Vec<TextRange>,
}

impl Prose<'_> {
    pub(crate) fn words(&self, range: Range<usize>) -> usize {
        let end = |r: &TextRange| (r.start + r.length) as usize;
        let first = self.skipped.partition_point(|r| end(r) <= range.start);
        let mut at = first.checked_sub(1).map_or(0, |i| end(&self.skipped[i]));
        let mut words = 0;
        for r in self.skipped[first..]
            .iter()
            .chain([&span(self.units.len(), 0)])
        {
            let (from, to) = (at.max(range.start), (r.start as usize).min(range.end));
            if from < to {
                words += count(&self.units[from..to]);
            }
            if to == range.end {
                break;
            }
            at = end(r);
        }
        words
    }
}

fn count(prose: &[u16]) -> usize {
    let (mut words, mut lettered) = (0, false);
    for c in char::decode_utf16(prose.iter().copied()) {
        let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
        if c.is_whitespace() || "{}$&_^~\\%".contains(c) {
            words += lettered as usize;
            lettered = false;
        } else {
            lettered |= c.is_alphabetic();
        }
    }
    words + lettered as usize
}
