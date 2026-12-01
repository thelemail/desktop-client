use std::ops::Range;
use std::sync::Arc;

use crate::model::{Doc, Inline, Node};

#[derive(Clone, Debug)]
pub enum Step {
    Inline {
        path: Vec<usize>,
        range: Range<usize>,
        content: Inline,
    },
    Nodes {
        path: Vec<usize>,
        range: Range<usize>,
        nodes: Vec<Node>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepError;

impl Step {
    pub fn apply(&self, doc: &Doc) -> Result<(Doc, Step), StepError> {
        let mut next = doc.clone();
        match self {
            Step::Inline {
                path,
                range,
                content,
            } => {
                let (index, parent) = path.split_last().ok_or(StepError)?;
                let removed = next
                    .edit_children(parent, |children| {
                        let Some(Node::Para(para)) = children.get_mut(*index) else {
                            return Err(StepError);
                        };
                        let text = para.content.text();
                        if range.start > range.end
                            || range.end > text.len()
                            || !text.is_char_boundary(range.start)
                            || !text.is_char_boundary(range.end)
                        {
                            return Err(StepError);
                        }
                        let removed = para.content.slice(range.clone());
                        let para = Arc::make_mut(para);
                        para.content = para.content.replace(range.clone(), content);
                        Ok(removed)
                    })
                    .ok_or(StepError)??;
                Ok((
                    next,
                    Step::Inline {
                        path: path.clone(),
                        range: range.start..range.start + content.len(),
                        content: removed,
                    },
                ))
            }
            Step::Nodes { path, range, nodes } => {
                let removed = next
                    .edit_children(path, |children| {
                        if range.start > range.end || range.end > children.len() {
                            return Err(StepError);
                        }
                        Ok(children
                            .splice(range.clone(), nodes.iter().cloned())
                            .collect::<Vec<_>>())
                    })
                    .ok_or(StepError)??;
                if next.children().is_empty() {
                    return Err(StepError);
                }
                Ok((
                    next,
                    Step::Nodes {
                        path: path.clone(),
                        range: range.start..range.start + nodes.len(),
                        nodes: removed,
                    },
                ))
            }
        }
    }
}
