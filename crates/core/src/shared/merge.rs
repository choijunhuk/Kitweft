//! Pure bounded merge. No conflict text is written when edits overlap ambiguously.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Edit<T> {
    start: usize,
    end: usize,
    replacement: Vec<T>,
}

fn changes<T: Eq + Clone>(base: &[T], next: &[T]) -> Option<Vec<Edit<T>>> {
    let mut prefix = 0;
    while prefix < base.len().min(next.len()) && base[prefix] == next[prefix] {
        prefix += 1;
    }
    let mut end_base = base.len();
    let mut end_next = next.len();
    while end_base > prefix && end_next > prefix && base[end_base - 1] == next[end_next - 1] {
        end_base -= 1;
        end_next -= 1;
    }
    let (a, b) = (&base[prefix..end_base], &next[prefix..end_next]);
    // shortcut: large unrelated regions need explicit review; a bounded diff avoids quadratic memory.
    if (a.len() + 1).checked_mul(b.len() + 1)? > 1_000_000 {
        return None;
    }
    let width = b.len() + 1;
    let mut table = vec![0u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i * width + j] = if a[i] == b[j] {
                1 + table[(i + 1) * width + j + 1]
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut edits = Vec::new();
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        let start = i;
        let mut replacement = Vec::new();
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                break;
            }
            if j < b.len()
                && (i == a.len() || table[i * width + j + 1] >= table[(i + 1) * width + j])
            {
                replacement.push(b[j].clone());
                j += 1;
            } else {
                i += 1;
            }
        }
        edits.push(Edit {
            start: prefix + start,
            end: prefix + i,
            replacement,
        });
    }
    Some(edits)
}

// Split adjacent equal-length replacements only for explicit review, never during automatic publication.
fn review_changes<T: Eq + Clone>(base: &[T], next: &[T]) -> Option<Vec<Edit<T>>> {
    let edits = changes(base, next)?;
    let mut fine = Vec::new();
    for edit in edits {
        if edit.end - edit.start == edit.replacement.len() && edit.replacement.len() > 1 {
            for (offset, item) in edit.replacement.into_iter().enumerate() {
                if base[edit.start + offset] != item {
                    fine.push(Edit {
                        start: edit.start + offset,
                        end: edit.start + offset + 1,
                        replacement: vec![item],
                    });
                }
            }
        } else {
            fine.push(edit);
        }
    }
    Some(fine)
}

fn overlap<T>(a: &Edit<T>, b: &Edit<T>) -> bool {
    if a.start == a.end {
        return b.start <= a.start && a.start < b.end || b.start == a.start;
    }
    if b.start == b.end {
        return a.start <= b.start && b.start < a.end;
    }
    a.start < b.end && b.start < a.end
}

fn combine<T: Eq + Clone>(base: &[T], local: &[T], remote: &[T]) -> Option<Vec<T>> {
    if local == remote {
        return Some(local.to_vec());
    }
    if local == base {
        return Some(remote.to_vec());
    }
    if remote == base {
        return Some(local.to_vec());
    }
    let left = changes(base, local)?;
    let right = changes(base, remote)?;
    let mut merged = left;
    for edit in right {
        let conflicting = merged
            .iter()
            .enumerate()
            .filter(|(_, existing)| overlap(existing, &edit))
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        match conflicting.as_slice() {
            [] => merged.push(edit),
            [index] if merged[*index] == edit => {}
            _ => return None,
        }
    }
    apply(base, merged)
}

fn apply<T: Clone>(base: &[T], mut edits: Vec<Edit<T>>) -> Option<Vec<T>> {
    edits.sort_by_key(|e| (e.start, e.end));
    let mut output = Vec::new();
    let mut at = 0;
    for edit in edits {
        if edit.start < at {
            return None;
        }
        output.extend_from_slice(&base[at..edit.start]);
        output.extend(edit.replacement);
        at = edit.end;
    }
    output.extend_from_slice(&base[at..]);
    Some(output)
}

// Two writers changing different digits of the same number must not synthesize a third value.
fn units(line: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut chars = line.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c.is_ascii_digit() {
            while chars.next_if(|(_, next)| next.is_ascii_digit()).is_some() {}
        }
        let end = chars.peek().map_or(line.len(), |(offset, _)| *offset);
        pieces.push(&line[start..end]);
    }
    pieces
}

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

pub(super) fn merge(base: &str, local: &str, remote: &str) -> Option<String> {
    if base.len().max(local.len()).max(remote.len()) > 1024 * 1024 {
        return None;
    }
    let (base_lines, local_lines, remote_lines) = (lines(base), lines(local), lines(remote));
    if let Some(parts) = combine(&base_lines, &local_lines, &remote_lines) {
        return Some(parts.concat());
    }
    let mut left = changes(&base_lines, &local_lines)?;
    let mut right = changes(&base_lines, &remote_lines)?;
    let mut owned = Vec::new();
    for existing in &mut left {
        let matches = right
            .iter()
            .enumerate()
            .filter(|(_, other)| overlap(existing, other))
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        let [index] = matches.as_slice() else {
            if matches.is_empty() {
                continue;
            }
            return None;
        };
        if owned.iter().any(|(used, _, _)| used == index) {
            return None;
        }
        let other = &right[*index];
        if existing.start != other.start
            || existing.end != other.end
            || existing.end != existing.start + 1
            || existing.replacement.len() != 1
            || other.replacement.len() != 1
        {
            return None;
        }
        let (base_line, local_line, remote_line) = (
            base_lines[existing.start],
            existing.replacement[0],
            other.replacement[0],
        );
        let chars = combine(&units(base_line), &units(local_line), &units(remote_line))?;
        owned.push((
            *index,
            existing.start,
            chars.into_iter().collect::<String>(),
        ));
    }
    // Keep owned merged lines alive through the final assembly.
    for (_, start, _) in &owned {
        left.retain(|edit| edit.start != *start);
    }
    for (index, _, _) in owned.iter().rev() {
        right.remove(*index);
    }
    let mut merged = left;
    merged.extend(right);
    for (_, start, line) in &owned {
        merged.push(Edit {
            start: *start,
            end: *start + 1,
            replacement: vec![line.as_str()],
        });
    }
    apply(&base_lines, merged).map(|parts| parts.concat())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub start_line: usize,
    pub base: String,
    pub local: String,
    pub remote: String,
}

/// A bounded choice over overlapping edits. The shared file is never written here.
pub struct Resolution {
    hunks: Vec<Hunk>,
    fixed: Vec<String>,
}

impl Resolution {
    pub fn build(base: &str, local: &str, remote: &str) -> Option<Self> {
        if base.len().max(local.len()).max(remote.len()) > 1024 * 1024 {
            return None;
        }
        let source = lines(base);
        let left = review_changes(&source, &lines(local))?;
        let right = review_changes(&source, &lines(remote))?;
        if left.len() + right.len() > 128 {
            return None;
        }
        let all = left
            .iter()
            .cloned()
            .map(|e| (false, e))
            .chain(right.iter().cloned().map(|e| (true, e)))
            .collect::<Vec<_>>();
        let mut seen = vec![false; all.len()];
        let mut blocks = Vec::new();
        for seed in 0..all.len() {
            if seen[seed] {
                continue;
            }
            seen[seed] = true;
            let mut group = vec![seed];
            let mut at = 0;
            while at < group.len() {
                let i = group[at];
                for j in 0..all.len() {
                    if !seen[j] && all[i].0 != all[j].0 && overlap(&all[i].1, &all[j].1) {
                        seen[j] = true;
                        group.push(j);
                    }
                }
                at += 1;
            }
            let start = group.iter().map(|&i| all[i].1.start).min()?;
            let end = group.iter().map(|&i| all[i].1.end).max()?;
            let side = |remote_side: bool| -> Option<String> {
                let edits = group
                    .iter()
                    .filter(|&&i| all[i].0 == remote_side)
                    .map(|&i| {
                        let mut edit = all[i].1.clone();
                        edit.start -= start;
                        edit.end -= start;
                        edit
                    })
                    .collect::<Vec<_>>();
                apply(&source[start..end], edits).map(|parts| parts.concat())
            };
            let base_part = source[start..end].concat();
            let mut local_part = side(false)?;
            let mut remote_part = side(true)?;
            if end == start + 1
                && local_part != base_part
                && remote_part != base_part
                && local_part != remote_part
                && local_part.lines().count() == 1
                && remote_part.lines().count() == 1
            {
                let original = units(&base_part);
                let left_chars = review_changes(&original, &units(&local_part))?;
                let right_chars = review_changes(&original, &units(&remote_part))?;
                // Both alternatives include the other writer's non-overlapping character edits.
                let prefer = |selected: &[Edit<&str>], other: &[Edit<&str>]| -> Option<String> {
                    let mut retained = selected.to_vec();
                    retained.extend(
                        other
                            .iter()
                            .filter(|edit| !selected.iter().any(|pick| overlap(edit, pick)))
                            .cloned(),
                    );
                    Some(apply(&original, retained)?.concat())
                };
                (local_part, remote_part) = (
                    prefer(&left_chars, &right_chars)?,
                    prefer(&right_chars, &left_chars)?,
                );
            }
            blocks.push((start, end, base_part, local_part, remote_part));
        }
        blocks.sort_by_key(|(start, end, ..)| (*start, *end));
        let mut hunks = Vec::new();
        let mut fixed = Vec::new();
        let mut text = String::new();
        let mut cursor = 0;
        for (start, end, base, local, remote) in blocks {
            if start < cursor {
                return None;
            }
            text.extend(source[cursor..start].iter().copied());
            if local == base {
                text.push_str(&remote);
            } else if remote == base || local == remote {
                text.push_str(&local);
            } else {
                if hunks.len() >= 64 {
                    return None;
                }
                fixed.push(std::mem::take(&mut text));
                hunks.push(Hunk {
                    start_line: start + 1,
                    base,
                    local,
                    remote,
                });
            }
            cursor = end;
        }
        text.extend(source[cursor..].iter().copied());
        fixed.push(text);
        Some(Self { hunks, fixed })
    }

    pub fn hunks(&self) -> &[Hunk] {
        &self.hunks
    }

    pub fn finish(&self, choices: &[Option<bool>]) -> Option<String> {
        if choices.len() != self.hunks.len() || choices.iter().any(Option::is_none) {
            return None;
        }
        let mut result = String::new();
        for ((fixed, hunk), choice) in self.fixed.iter().zip(&self.hunks).zip(choices) {
            result.push_str(fixed);
            result.push_str(if (*choice)? {
                &hunk.remote
            } else {
                &hunk.local
            });
        }
        result.push_str(self.fixed.last()?);
        (result.len() <= super::LIMIT as usize).then_some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::merge;
    #[test]
    fn changing_two_digits_does_not_invent_a_number() {
        let (base, local, remote) = ("x = 10", "y = 20", "x = 15");
        assert_eq!(merge(base, local, remote), None);
        let resolution = super::Resolution::build(base, local, remote).unwrap();
        assert_eq!(resolution.finish(&[Some(false)]).unwrap(), "y = 20");
        assert_eq!(resolution.finish(&[Some(true)]).unwrap(), "y = 15");
    }
    #[test]
    fn selected_overlap_preserves_independent_edits_and_crlf() {
        let base = "first\r\ncommon\r\nlast\r\n";
        let local = "FIRST\r\n로컬\r\nlast\r\n";
        let remote = "first\r\n공유\r\nLAST\r\n";
        let review = super::Resolution::build(base, local, remote).unwrap();
        assert_eq!(review.hunks().len(), 1);
        assert_eq!(review.hunks()[0].start_line, 2);
        assert_eq!(review.hunks()[0].base, "common\r\n");
        assert_eq!(review.finish(&[]), None);
        assert_eq!(review.finish(&[None]), None);
        assert_eq!(
            review.finish(&[Some(false)]),
            Some("FIRST\r\n로컬\r\nLAST\r\n".into())
        );
        assert_eq!(
            review.finish(&[Some(true)]),
            Some("FIRST\r\n공유\r\nLAST\r\n".into())
        );
    }
    #[test]
    fn independent_characters_survive_either_conflict_choice() {
        let review = super::Resolution::build("abcdef\n", "abXdeY\n", "abZdef\n").unwrap();
        assert_eq!(review.finish(&[Some(false)]).as_deref(), Some("abXdeY\n"));
        assert_eq!(review.finish(&[Some(true)]).as_deref(), Some("abZdeY\n"));
        let korean =
            super::Resolution::build("가나다라\r\n", "가한달라\r\n", "가두다끝\r\n").unwrap();
        assert_eq!(
            korean.finish(&[Some(false)]).as_deref(),
            Some("가한달끝\r\n")
        );
        assert_eq!(
            korean.finish(&[Some(true)]).as_deref(),
            Some("가두달끝\r\n")
        );
        let direct = super::Resolution::build("abcdef\n", "abXdef\n", "abZdef\n").unwrap();
        assert_eq!(direct.hunks().len(), 1);
        assert_eq!(direct.finish(&[Some(false)]), Some("abXdef\n".into()));
    }
    #[test]
    fn inserted_and_deleted_regions_require_explicit_selection() {
        let insert = super::Resolution::build("a\nb\n", "a\nlocal\nb\n", "a\nremote\nb\n").unwrap();
        assert_eq!(insert.hunks()[0].base, "");
        assert_eq!(insert.finish(&[Some(true)]), Some("a\nremote\nb\n".into()));
        let remove = super::Resolution::build("a\nb\n", "a\n", "a\nother\n").unwrap();
        assert_eq!(remove.finish(&[Some(false)]), Some("a\n".into()));
        assert_eq!(remove.finish(&[Some(true)]), Some("a\nother\n".into()));
    }
    #[test]
    fn large_or_ambiguous_changes_never_offer_a_partial_result() {
        let base = "a\n".repeat(1100);
        assert!(
            super::Resolution::build(&base, &"b\n".repeat(1100), &"c\n".repeat(1100)).is_none()
        );
        assert!(super::Resolution::build(&"x".repeat(1_048_577), "a", "b").is_none());
        let review = super::Resolution::build("a\n", "b\n", "c\n").unwrap();
        assert_eq!(review.finish(&[Some(true), Some(false)]), None);
    }
    #[test]
    fn independent_lines_and_endings() {
        assert_eq!(
            merge("a\r\nb\r\nc\r\n", "A\r\nb\r\nc\r\n", "a\r\nb\r\nC\r\n"),
            Some("A\r\nb\r\nC\r\n".into())
        );
        assert_eq!(
            merge("a\nb\nc", "A\nb\nc", "a\nb\nC"),
            Some("A\nb\nC".into())
        );
    }
    #[test]
    fn unicode_changes_on_same_line() {
        assert_eq!(
            merge("가나다 라마바\n", "가X다 라마바\n", "가나다 라Y바\n"),
            Some("가X다 라Y바\n".into())
        );
        assert_eq!(
            merge("abcdef\n", "abXdef\n", "abcdeY\n"),
            Some("abXdeY\n".into())
        );
    }
    #[test]
    fn several_same_line_and_independent_line_edits() {
        assert_eq!(
            merge(
                "abcdef\nkeep\nuvwxyz\n",
                "abXdef\nkeep\nuvWxyz\n",
                "abcdeY\nkeep\nuvwxyZ\n"
            ),
            Some("abXdeY\nkeep\nuvWxyZ\n".into())
        );
        assert_eq!(
            merge("left\nright\n", "LEFT\nright\n", "left\nRIGHT\n"),
            Some("LEFT\nRIGHT\n".into())
        );
    }
    #[test]
    fn overlap_and_insert_conflicts() {
        assert_eq!(merge("a\nb\n", "A\nb\n", "A\nb\n"), Some("A\nb\n".into()));
        assert_eq!(merge("a\n", "x\na\n", "y\na\n"), None);
        assert_eq!(merge("abcdef\n", "abXdef\n", "abYdef\n"), None);
    }
    #[test]
    fn refuses_large_ambiguous_diff() {
        let base = "a\n".repeat(1100);
        let left = "b\n".repeat(1100);
        let right = "c\n".repeat(1100);
        assert_eq!(merge(&base, &left, &right), None);
    }
}
