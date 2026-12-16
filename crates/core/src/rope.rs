//! Persistent UTF-8 chunk tree for editor snapshots.
use std::{ops::Range, sync::Arc};
const CHUNK: usize = 64 * 1024;
#[derive(Clone)]
struct Piece {
    text: Arc<str>,
    range: Range<usize>,
}
#[derive(Clone)]
enum Node {
    Leaf(Piece),
    Branch {
        left: Arc<Node>,
        right: Arc<Node>,
        len: usize,
        height: u8,
    },
}
type Link = Option<Arc<Node>>;
impl Node {
    fn len(&self) -> usize {
        match self {
            Self::Leaf(p) => p.range.len(),
            Self::Branch { len, .. } => *len,
        }
    }
    fn height(&self) -> u8 {
        match self {
            Self::Leaf(_) => 1,
            Self::Branch { height, .. } => *height,
        }
    }
}
fn join(left: Option<Arc<Node>>, right: Option<Arc<Node>>) -> Option<Arc<Node>> {
    match (left, right) {
        (None, r) => r,
        (l, None) => l,
        (Some(l), Some(r)) => {
            let len = l.len() + r.len();
            let height = 1 + l.height().max(r.height());
            let node = Arc::new(Node::Branch {
                left: l,
                right: r,
                len,
                height,
            });
            if height > 64 {
                let mut leaves = Vec::new();
                collect(&node, &mut leaves);
                build(&leaves)
            } else {
                Some(node)
            }
        }
    }
}
fn collect(node: &Arc<Node>, out: &mut Vec<Arc<Node>>) {
    match node.as_ref() {
        Node::Leaf(_) => out.push(node.clone()),
        Node::Branch { left, right, .. } => {
            collect(left, out);
            collect(right, out)
        }
    }
}
fn build(nodes: &[Arc<Node>]) -> Option<Arc<Node>> {
    if nodes.is_empty() {
        None
    } else if nodes.len() == 1 {
        Some(nodes[0].clone())
    } else {
        let mid = nodes.len() / 2;
        join(build(&nodes[..mid]), build(&nodes[mid..]))
    }
}
fn split(node: Link, offset: usize) -> Option<(Link, Link)> {
    let Some(node) = node else {
        return (offset == 0).then_some((None, None));
    };
    if offset > node.len() {
        return None;
    }
    if offset == 0 {
        return Some((None, Some(node)));
    }
    if offset == node.len() {
        return Some((Some(node), None));
    }
    match node.as_ref() {
        Node::Leaf(p) => {
            let at = p.range.start + offset;
            if !p.text.is_char_boundary(at) {
                return None;
            }
            Some((
                Some(Arc::new(Node::Leaf(Piece {
                    text: p.text.clone(),
                    range: p.range.start..at,
                }))),
                Some(Arc::new(Node::Leaf(Piece {
                    text: p.text.clone(),
                    range: at..p.range.end,
                }))),
            ))
        }
        Node::Branch { left, right, .. } => {
            if offset < left.len() {
                let (a, b) = split(Some(left.clone()), offset)?;
                Some((a, join(b, Some(right.clone()))))
            } else if offset == left.len() {
                Some((Some(left.clone()), Some(right.clone())))
            } else {
                let (a, b) = split(Some(right.clone()), offset - left.len())?;
                Some((join(Some(left.clone()), a), b))
            }
        }
    }
}
#[derive(Clone)]
pub struct Rope {
    root: Option<Arc<Node>>,
    len: usize,
}
impl Rope {
    pub fn new(text: &str) -> Self {
        let mut nodes = Vec::new();
        let mut start = 0;
        while start < text.len() {
            let mut end = (start + CHUNK).min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1
            }
            let chunk: Arc<str> = Arc::from(&text[start..end]);
            nodes.push(Arc::new(Node::Leaf(Piece {
                range: 0..chunk.len(),
                text: chunk,
            })));
            start = end
        }
        Self {
            root: build(&nodes),
            len: text.len(),
        }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn chunks(&self) -> usize {
        let mut leaves = Vec::new();
        if let Some(root) = &self.root {
            collect(root, &mut leaves)
        }
        leaves.len()
    }
    pub fn to_text(&self) -> String {
        let mut out = String::with_capacity(self.len);
        fn write(node: &Node, out: &mut String) {
            match node {
                Node::Leaf(p) => out.push_str(&p.text[p.range.clone()]),
                Node::Branch { left, right, .. } => {
                    write(left, out);
                    write(right, out)
                }
            }
        }
        if let Some(root) = &self.root {
            write(root, &mut out)
        }
        out
    }
    pub fn splice(&self, range: Range<usize>, inserted: &str) -> Option<Self> {
        if range.start > range.end || range.end > self.len {
            return None;
        }
        let (left, rest) = split(self.root.clone(), range.start)?;
        let (_, right) = split(rest, range.len())?;
        let len = self
            .len
            .checked_sub(range.len())?
            .checked_add(inserted.len())?;
        Some(Self {
            root: join(join(left, Self::new(inserted).root), right),
            len,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edits_share_tree_and_match_string() {
        let text = format!("{}🦀{}", "a".repeat(CHUNK - 1), "b".repeat(CHUNK + 1));
        let first = Rope::new(&text);
        let second = first.splice(CHUNK - 1..CHUNK + 3, "한글").unwrap();
        assert_eq!(
            second.to_text(),
            crate::document::splice(&text, CHUNK - 1..CHUNK + 3, "한글").unwrap()
        );
        assert_eq!(first.to_text(), text);
        assert!(first.splice(CHUNK..CHUNK + 1, "x").is_none());
        assert!(first.chunks() > 1);
        let mut rope = Rope::new("a🦀b");
        let mut string = "a🦀b".to_owned();
        for (range, insert) in [(1..5, "한"), (0..0, "🍀"), (8..9, "z")] {
            rope = rope.splice(range.clone(), insert).unwrap();
            string = crate::document::splice(&string, range, insert).unwrap();
            assert_eq!(rope.to_text(), string)
        }
    }
    #[test]
    fn many_unicode_edits_preserve_earlier_versions() {
        let mut text = "한🦀abc\n".to_owned();
        let mut rope = Rope::new(&text);
        let mut saved = Vec::new();
        let mut seed = 17u64;
        for _ in 0..500 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let offsets = text
                .char_indices()
                .map(|(i, _)| i)
                .chain(std::iter::once(text.len()))
                .collect::<Vec<_>>();
            let start = (seed as usize) % offsets.len();
            let end = (start + ((seed >> 32) as usize) % 3).min(offsets.len() - 1);
            let range = offsets[start]..offsets[end];
            let inserted = if seed & 1 == 0 { "🍀" } else { "x" };
            if saved.len() < 20 {
                saved.push((rope.clone(), text.clone()));
            }
            rope = rope.splice(range.clone(), inserted).unwrap();
            text = crate::document::splice(&text, range, inserted).unwrap();
            assert_eq!(rope.to_text(), text);
        }
        for (snapshot, old) in saved {
            assert_eq!(snapshot.to_text(), old)
        }
    }
}
