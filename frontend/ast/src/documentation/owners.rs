use super::{Block, Text};
use crate::{
    ast::{Entry, ExprKind, Field, ImplMember, Item, ItemKind, Member, Module},
    token::Span,
};
use alloc::vec::Vec;

impl Module {
    /// Documentation attached to the named definition at `offset`.
    /// Module documentation is separate and never inherited by a definition.
    #[must_use]
    pub fn documentation_at(&self, offset: usize) -> Option<&str> {
        self.documentation_text_at(offset).map(|text| &**text)
    }

    /// Owned documentation and source mappings for a named definition.
    #[must_use]
    pub fn documentation_text_at(&self, offset: usize) -> Option<&Text> {
        self.documentation_blocks().into_iter().find_map(|block| {
            let name = block.name?;
            (name.start..name.end)
                .contains(&offset)
                .then_some(block.text)
        })
    }

    /// All attached documentation, including module and unnamed impl owners.
    /// Owner spans identify syntax; source mappings identify documentation content.
    #[must_use]
    pub fn documentation_blocks(&self) -> Vec<Block<'_>> {
        let mut blocks = Vec::new();
        push(&mut blocks, None, None, self.doc.as_ref());
        for entry in &self.entries {
            if let Entry::Item(item) = entry {
                item_blocks(item, &mut blocks);
            }
        }
        for expression in &self.expressions {
            if let ExprKind::Bind { pattern, doc, .. } = &expression.kind {
                let name = self.pattern(*pattern).map(|pattern| pattern.span);
                push(&mut blocks, Some(expression.span), name, doc.as_ref());
            }
        }
        blocks.retain(|block| {
            block.owner.is_none_or(|owner| {
                self.malformed
                    .iter()
                    .all(|bad| owner.end <= bad.start || bad.end <= owner.start)
            })
        });
        blocks.sort_by_key(|block| {
            block.text.lines.first().map(|line| line.source.start)
        });
        blocks
    }
}

fn item_blocks<'a>(item: &'a Item, blocks: &mut Vec<Block<'a>>) {
    let name = match &item.kind {
        ItemKind::Type { name, .. } | ItemKind::Declare { name, .. } => {
            Some(name.span)
        }
        ItemKind::Impl { .. } | ItemKind::Use { .. } => None,
    };
    push(blocks, Some(item.span), name, item.doc.as_ref());
    match &item.kind {
        ItemKind::Type { members, .. } => {
            for member in members.iter().flatten() {
                match member {
                    Member::Field(field) => field_block(field, blocks),
                    Member::Constructor {
                        name,
                        doc,
                        fields,
                        span,
                    } => {
                        push(
                            blocks,
                            Some(*span),
                            Some(name.span),
                            doc.as_ref(),
                        );
                        for field in fields {
                            field_block(field, blocks);
                        }
                    }
                }
            }
        }
        ItemKind::Impl { members, .. } => {
            for member in members {
                match member {
                    ImplMember::Named {
                        name, doc, span, ..
                    } => {
                        push(
                            blocks,
                            Some(*span),
                            Some(name.span),
                            doc.as_ref(),
                        );
                    }
                    ImplMember::Constructor { doc, arm } => {
                        push(blocks, Some(arm.span), None, doc.as_ref());
                    }
                }
            }
        }
        ItemKind::Declare { .. } | ItemKind::Use { .. } => {}
    }
}

fn field_block<'a>(field: &'a Field, blocks: &mut Vec<Block<'a>>) {
    push(
        blocks,
        Some(field.span),
        Some(field.name.span),
        field.doc.as_ref(),
    );
}

fn push<'a>(
    blocks: &mut Vec<Block<'a>>,
    owner: Option<Span>,
    name: Option<Span>,
    doc: Option<&'a Text>,
) {
    if let Some(text) = doc {
        blocks.push(Block { owner, name, text });
    }
}
