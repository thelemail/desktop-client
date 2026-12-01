use std::sync::Arc;

use crate::model::{Container, Inline, Kind, Node};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Range {
    pub parent: Vec<usize>,
    pub start: usize,
    pub end: usize,
}

pub(crate) fn node<'a>(nodes: &'a [Node], path: &[usize]) -> Option<&'a Node> {
    let (first, rest) = path.split_first()?;
    let node = nodes.get(*first)?;
    if rest.is_empty() {
        return Some(node);
    }
    self::node(&node.as_container()?.children, rest)
}

pub(crate) fn kind(nodes: &[Node], path: &[usize]) -> Option<Kind> {
    node(nodes, path).and_then(Node::kind)
}

pub(crate) fn children<'a>(nodes: &'a [Node], path: &[usize]) -> &'a [Node] {
    if path.is_empty() {
        return nodes;
    }
    node(nodes, path)
        .and_then(Node::as_container)
        .map(|c| c.children.as_slice())
        .unwrap_or_default()
}

pub(crate) fn children_mut<'a>(nodes: &'a mut Vec<Node>, path: &[usize]) -> &'a mut Vec<Node> {
    match path.split_first() {
        None => nodes,
        Some((index, rest)) => match &mut nodes[*index] {
            Node::Container(container) => {
                children_mut(&mut Arc::make_mut(container).children, rest)
            }
            Node::Para(_) => unreachable!("path through a paragraph"),
        },
    }
}

pub(crate) fn para_path(nodes: &[Node], key: u64) -> Option<Vec<usize>> {
    for (index, node) in nodes.iter().enumerate() {
        match node {
            Node::Para(para) if para.key == key => return Some(vec![index]),
            Node::Para(_) => {}
            Node::Container(container) => {
                if let Some(mut rest) = para_path(&container.children, key) {
                    rest.insert(0, index);
                    return Some(rest);
                }
            }
        }
    }
    None
}

pub(crate) fn rebuilt(container: &Container, children: Vec<Node>) -> Node {
    Node::Container(Arc::new(Container {
        key: container.key,
        kind: container.kind,
        children,
    }))
}

pub(crate) fn valid(kind: Option<Kind>, children: &[Node]) -> bool {
    let Some(first) = children.first() else {
        return false;
    };
    let item = |n: &Node| n.kind() == Some(Kind::Item);
    match kind {
        Some(k) if k.is_list() => children.iter().all(item),
        Some(Kind::Item) => first.as_para().is_some() && !children.iter().any(item),
        _ => !children.iter().any(item),
    }
}

fn can_replace(
    kind: Option<Kind>,
    children: &[Node],
    from: usize,
    to: usize,
    content: &[Node],
) -> bool {
    let mut next = children[..from].to_vec();
    next.extend(content.iter().cloned());
    next.extend(children[to..].iter().cloned());
    valid(kind, &next)
}

fn can_cut(kind: Option<Kind>, children: &[Node], start: usize, end: usize) -> bool {
    (start == 0 || valid(kind, &children[..start]))
        && (end == children.len() || valid(kind, &children[end..]))
}

pub(crate) fn block_range(
    nodes: &[Node],
    a: &[usize],
    b: &[usize],
    pred: impl Fn(Option<Kind>) -> bool,
) -> Option<Range> {
    for depth in (0..a.len()).rev() {
        let parent = &a[..depth];
        if b.len() > depth && b[..depth] == *parent && pred(kind(nodes, parent)) {
            return Some(Range {
                parent: parent.to_vec(),
                start: a[depth],
                end: b[depth] + 1,
            });
        }
    }
    None
}

pub(crate) fn lift_target(nodes: &[Node], range: &Range) -> Option<usize> {
    let content = &children(nodes, &range.parent)[range.start..range.end];
    let depth = range.parent.len();
    let mut d = depth;
    loop {
        let (path, start, end) = if d == depth {
            (&range.parent[..], range.start, range.end)
        } else {
            (&range.parent[..d], range.parent[d], range.parent[d] + 1)
        };
        let kind = kind(nodes, path);
        let siblings = children(nodes, path);
        if d < depth && can_replace(kind, siblings, start, end, content) {
            return Some(d);
        }
        if d == 0 || !can_cut(kind, siblings, start, end) {
            return None;
        }
        d -= 1;
    }
}

pub(crate) fn lift(nodes: &mut Vec<Node>, mut range: Range, target: usize) -> Range {
    while range.parent.len() > target {
        let Some(Node::Container(container)) = node(nodes, &range.parent).cloned() else {
            break;
        };
        let before = container.children[..range.start].to_vec();
        let middle = container.children[range.start..range.end].to_vec();
        let after = container.children[range.end..].to_vec();
        let has_before = !before.is_empty();
        let mut replacement = Vec::new();
        if has_before {
            replacement.push(rebuilt(&container, before));
        }
        let count = middle.len();
        replacement.extend(middle);
        if !after.is_empty() {
            replacement.push(if has_before {
                Node::container(container.kind, after)
            } else {
                rebuilt(&container, after)
            });
        }
        let (index, grand) = range.parent.split_last().expect("container path");
        let index = *index;
        let grand = grand.to_vec();
        children_mut(nodes, &grand).splice(index..index + 1, replacement);
        let start = index + usize::from(has_before);
        range = Range {
            parent: grand,
            start,
            end: start + count,
        };
    }
    range
}

pub(crate) fn lift_range(nodes: &mut Vec<Node>, range: &Range) -> bool {
    match lift_target(nodes, range) {
        Some(target) => {
            lift(nodes, range.clone(), target);
            true
        }
        None => false,
    }
}

pub(crate) fn wrap(nodes: &mut Vec<Node>, range: &Range, kind: Kind) {
    let siblings = children_mut(nodes, &range.parent);
    let wrapped: Vec<Node> = siblings.drain(range.start..range.end).collect();
    siblings.insert(range.start, Node::container(kind, wrapped));
}

pub(crate) fn can_wrap(nodes: &[Node], range: &Range, kind: Kind) -> bool {
    let siblings = children(nodes, &range.parent);
    let content = &siblings[range.start..range.end];
    let inner = if kind.is_list() {
        content.first().and_then(Node::as_para).is_some()
            && !content.iter().any(|n| n.kind() == Some(Kind::Item))
    } else {
        valid(Some(kind), content)
    };
    inner
        && can_replace(
            self::kind(nodes, &range.parent),
            siblings,
            range.start,
            range.end,
            &[Node::container(kind, vec![Node::para(Inline::new())])],
        )
}

pub(crate) fn wrap_in_list(nodes: &mut Vec<Node>, range: &Range, kind: Kind) {
    let siblings = children_mut(nodes, &range.parent);
    let content: Vec<Node> = siblings.drain(range.start..range.end).collect();
    let mut items: Vec<Vec<Node>> = Vec::new();
    for node in content {
        match (node.as_para().is_some(), items.last_mut()) {
            (false, Some(last)) => last.push(node),
            _ => items.push(vec![node]),
        }
    }
    let items = items
        .into_iter()
        .map(|children| Node::container(Kind::Item, children))
        .collect();
    siblings.insert(range.start, Node::container(kind, items));
}

pub(crate) fn same_list(a: Kind, b: Kind) -> bool {
    matches!(
        (a, b),
        (Kind::BulletList, Kind::BulletList) | (Kind::OrderedList { .. }, Kind::OrderedList { .. })
    )
}

pub(crate) fn join_list_around(nodes: &mut Vec<Node>, list: &[usize]) {
    let Some(kind) = kind(nodes, list) else {
        return;
    };
    let (mut index, parent) = match list.split_last() {
        Some((index, parent)) => (*index, parent.to_vec()),
        None => return,
    };
    let siblings = children_mut(nodes, &parent);
    let merge = |first: &Node, second: &Node| -> Node {
        let first = first.as_container().expect("list");
        let mut joined = first.children.clone();
        joined.extend(
            second
                .as_container()
                .expect("list")
                .children
                .iter()
                .cloned(),
        );
        rebuilt(first, joined)
    };
    if index > 0
        && siblings[index - 1]
            .kind()
            .is_some_and(|k| same_list(k, kind))
    {
        let joined = merge(&siblings[index - 1], &siblings[index]);
        siblings.splice(index - 1..index + 1, [joined]);
        index -= 1;
    }
    if siblings
        .get(index + 1)
        .and_then(Node::kind)
        .is_some_and(|k| same_list(k, kind))
    {
        let joined = merge(&siblings[index], &siblings[index + 1]);
        siblings.splice(index..index + 2, [joined]);
    }
}

pub(crate) fn lift_list_item(nodes: &mut Vec<Node>, a: &[usize], b: &[usize]) -> bool {
    let Some(range) = block_range(nodes, a, b, |k| k.is_some_and(Kind::is_list)) else {
        return false;
    };
    let outer = &range.parent[..range.parent.len() - 1];
    if kind(nodes, outer) == Some(Kind::Item) {
        lift_to_outer_list(nodes, range)
    } else {
        lift_out_of_list(nodes, range)
    }
}

fn lift_to_outer_list(nodes: &mut Vec<Node>, range: Range) -> bool {
    let mut trial = nodes.clone();
    let Some(Node::Container(list)) = node(&trial, &range.parent).cloned() else {
        return false;
    };
    if range.end < list.children.len() {
        let following = list.children[range.end..].to_vec();
        let mut kept = list.children[..range.end].to_vec();
        if let Some(Node::Container(last)) = kept.last() {
            let mut children = last.children.clone();
            children.push(Node::container(list.kind, following));
            *kept.last_mut().expect("last item") = rebuilt(last, children);
        }
        let (index, parent) = range.parent.split_last().expect("list path");
        children_mut(&mut trial, parent)[*index] = rebuilt(&list, kept);
    }
    if !lift_range(&mut trial, &range) {
        return false;
    }
    *nodes = trial;
    true
}

fn lift_out_of_list(nodes: &mut Vec<Node>, range: Range) -> bool {
    let Some(Node::Container(list)) = node(nodes, &range.parent).cloned() else {
        return false;
    };
    let merged: Vec<Node> = list.children[range.start..range.end]
        .iter()
        .filter_map(Node::as_container)
        .flat_map(|item| item.children.iter().cloned())
        .collect();
    let before = list.children[..range.start].to_vec();
    let after = list.children[range.end..].to_vec();
    let mut replacement = Vec::new();
    let has_before = !before.is_empty();
    if has_before {
        replacement.push(rebuilt(&list, before));
    }
    replacement.extend(merged);
    if !after.is_empty() {
        replacement.push(if has_before {
            Node::container(list.kind, after)
        } else {
            rebuilt(&list, after)
        });
    }
    let (index, parent) = range.parent.split_last().expect("list path");
    let index = *index;
    let parent = parent.to_vec();
    if !valid(kind(nodes, &parent), &{
        let mut next = children(nodes, &parent).to_vec();
        next.splice(index..index + 1, replacement.iter().cloned());
        next
    }) {
        return false;
    }
    children_mut(nodes, &parent).splice(index..index + 1, replacement);
    true
}

pub(crate) fn sink_list_item(nodes: &mut Vec<Node>, a: &[usize], b: &[usize]) -> bool {
    let Some(range) = block_range(nodes, a, b, |k| k.is_some_and(Kind::is_list)) else {
        return false;
    };
    if range.start == 0 {
        return false;
    }
    let Some(Node::Container(list)) = node(nodes, &range.parent).cloned() else {
        return false;
    };
    let Some(Node::Container(before)) = list.children.get(range.start - 1).cloned() else {
        return false;
    };
    let moved = list.children[range.start..range.end].to_vec();
    let mut children = before.children.clone();
    match children.last() {
        Some(Node::Container(nested)) if same_list(nested.kind, list.kind) => {
            let mut items = nested.children.clone();
            items.extend(moved);
            let nested = rebuilt(nested, items);
            *children.last_mut().expect("nested list") = nested;
        }
        _ => {
            let kind = match list.kind {
                Kind::OrderedList { .. } => Kind::OrderedList { start: 1 },
                kind => kind,
            };
            children.push(Node::container(kind, moved));
        }
    }
    let mut items = list.children.clone();
    items.splice(range.start - 1..range.end, [rebuilt(&before, children)]);
    let (index, parent) = range.parent.split_last().expect("list path");
    children_mut(nodes, parent)[*index] = rebuilt(&list, items);
    true
}

pub(crate) fn last_signature(nodes: &[Node]) -> Option<Vec<usize>> {
    let mut found = None;
    for (index, node) in nodes.iter().enumerate() {
        if let Node::Container(container) = node {
            if container.kind == Kind::Signature {
                found = Some(vec![index]);
            }
            if let Some(mut inner) = last_signature(&container.children) {
                inner.insert(0, index);
                found = Some(inner);
            }
        }
    }
    found
}
