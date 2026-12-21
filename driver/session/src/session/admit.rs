//! The admission view of a session: hidden accessors and operations for fipe-admit.

use super::{preview, type_nodes, Accepted, Diagnostic, Last, Report, Session};
use crate::{
    ast::Module,
    check::Preparation,
    decl::Declarations,
    embed::{Outcome, Reply},
};
use alloc::{string::String, vec::Vec};

impl Session {
    /// Internal access for the source-owning checked boundary in `fipe-admit`.
    /// A public Report or checked diagnostic view must never expose this
    /// session's indexed alias.
    #[doc(hidden)]
    pub fn admission_tables(
        &self,
    ) -> Option<core::cell::Ref<'_, crate::hir::Tables>> {
        self.index.as_ref().map(crate::lowering::Index::tables)
    }

    #[doc(hidden)]
    pub fn admission_sources(
        &self,
    ) -> crate::resolve::sources::SourceContext<'_> {
        self.declared.sources(&self.files)
    }

    #[doc(hidden)]
    pub fn admission_files(&self) -> &[(String, Module)] {
        &self.files
    }

    #[doc(hidden)]
    pub const fn admission_declarations(&self) -> &Declarations {
        &self.declarations
    }

    #[doc(hidden)]
    pub fn admission_waiting(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.waiting.is_some())
    }

    #[doc(hidden)]
    pub const fn admission_take_last(&mut self) -> Option<Last> {
        self.last.take()
    }
    #[doc(hidden)]
    pub fn admission_restore_last(&mut self, last: Option<Last>) {
        self.last = last;
    }

    #[doc(hidden)]
    pub fn admission_abandon(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.withdraw_files(&pending.loaded, pending.prepared);
            self.absent = pending.absent_before;
            self.declared.end_unit();
        }
    }

    /// Build the exact immutable post-Journal catalog without consuming Last.
    /// The caller has already checked its private producer-bound accepted ticket.
    #[doc(hidden)]
    pub fn admission_withdraw_preview(
        &self,
        line: Accepted,
        checkpoint: Option<&Last>,
        limits: crate::meter::declarations::Limits,
        meter: &alloc::rc::Rc<crate::meter::RunMeter>,
    ) -> Result<
        Option<crate::capture::copy::WithdrawalPreview>,
        crate::meter::PrepareError,
    > {
        use crate::capture::copy::WithdrawalPreview;
        use crate::meter::PrepareError;
        use crate::value::copy::{prepare_error, tables::TableCopy, Copier};
        let Some(last) = checkpoint
            .or(self.last.as_ref())
            .filter(|last| last.serial == line.serial)
        else {
            return Ok(None);
        };
        let copier = Copier {
            meter: alloc::rc::Rc::clone(meter),
        };
        let tables = match (self.index.as_ref(), last.journal.as_ref()) {
            (Some(index), Some(journal)) => {
                preview::admission_preview(index, journal, &copier)
            }
            (Some(index), None) => {
                copier.tables(&index.tables()).map(TableCopy)
            }
            (None, _) => {
                copier.tables(&crate::hir::Tables::default()).map(TableCopy)
            }
        }
        .map_err(|bound| PrepareError::LimitExceeded { bound })?;
        let mut loaded = last.loaded.clone();
        if let Some(pending) = &self.pending {
            loaded.extend_from_slice(&pending.loaded);
        }
        let files = crate::infer::declarations::copy_files_without(
            &self.files,
            &loaded,
            limits,
            alloc::rc::Rc::clone(meter),
        )
        .map_err(|error| prepare_error(error, meter))?;
        let end = self
            .lines
            .last()
            .map_or(self.source.len(), |(_, start)| *start);
        let source = &self.source[..end];
        meter
            .work(u64::try_from(source.len()).unwrap_or(u64::MAX))
            .map_err(|bound| PrepareError::LimitExceeded { bound })?;
        Ok(Some(WithdrawalPreview {
            tables,
            files,
            source: String::from(source),
        }))
    }

    #[doc(hidden)]
    pub fn admission_line(
        &mut self,
        text: &str,
        context: &dyn Preparation,
    ) -> Outcome<Report> {
        self.start(text, true, Some(context))
    }
    #[doc(hidden)]
    pub fn admission_query(
        &mut self,
        text: &str,
        context: &dyn Preparation,
    ) -> Outcome<Report> {
        self.start(text, false, Some(context))
    }
    /// What [`Clone`] duplicates, for the query that copies the session to
    /// pay for: `(bytes, entries)`, each held once.
    ///
    /// Bytes are the text the session holds: the source and its lines,
    /// each declaration module's and loaded file's text, the absent and
    /// withdrawn names, and a waiting line's text, stems and file errors'
    /// stems. A line's module adds no bytes: its text is already counted
    /// once in the lines, and its spans are offsets into the whole source.
    ///
    /// Entries are the parsed nodes of every line, file and declaration
    /// module, the frame's bindings, the declared cache, the settled
    /// entries, the table nodes and a waiting line's file errors.
    ///
    /// Types are unshared trees, which `Clone` copies node by node, and a
    /// line's types can be far larger than its parse: `(a, a)` doubles
    /// the type of `a`. So entries also count the type nodes of each
    /// line's expressions and bindings, of the frame's bindings and of
    /// the weak variables. The other types a line's typing holds (its
    /// calls' instantiations, its schemes before freezing) are copies of
    /// or parts of those, and its resolution grows with its parse. The
    /// last line's undo holds what that line replaced in the frame.
    #[doc(hidden)]
    pub fn admission_copy_size(&self) -> (usize, usize) {
        let nodes = |m: &Module| {
            m.entries.len()
                + m.expressions.len()
                + m.patterns.len()
                + m.types.len()
        };
        let declarations = &self.declarations;
        // Declaration modules and files are parsed from their own text, so
        // a span end is the module's size.
        let own = core::iter::once(&declarations.prelude)
            .chain(&declarations.commands)
            .chain(&declarations.modules)
            .map(|n| &n.module)
            .chain(self.files.iter().map(|(_, m)| m));
        let (mut bytes, mut entries) = (self.source.len(), 0usize);
        for m in own {
            bytes = bytes.saturating_add(m.span.end);
            entries = entries.saturating_add(nodes(m));
        }
        let scheme = |s: &crate::types::Scheme| type_nodes(&s.ty);
        let frame = &self.frame;
        for (index, line) in frame.lines().iter().enumerate() {
            let expressions = line.typed.expressions.iter().flatten();
            let bindings = line.typed.bindings.iter().flatten().map(scheme);
            entries = expressions.map(type_nodes).chain(bindings).fold(
                entries.saturating_add(nodes(&frame.accepted.modules()[index])),
                usize::saturating_add,
            );
        }
        let locals = self.frame.locals.values().map(|local| {
            scheme(&local.scheme) + local.owner.as_ref().map_or(0, type_nodes)
        });
        let weak = self.frame.weak.bindings().iter().flatten().map(type_nodes);
        entries = locals.chain(weak).fold(entries, usize::saturating_add);
        let mut held = |text: &String| bytes = bytes.saturating_add(text.len());
        self.absent
            .iter()
            .chain(&self.withdrawn)
            .for_each(&mut held);
        self.lines.iter().map(|(text, _)| text).for_each(&mut held);
        if let Some(p) = &self.pending {
            held(&p.text);
            p.waiting.iter().chain(&p.absent).for_each(&mut held);
            p.loaded.iter().chain(&p.absent_before).for_each(&mut held);
            for error in &p.errors {
                if let Diagnostic::File { stem, .. } = error {
                    held(stem);
                }
            }
            entries = entries.saturating_add(p.errors.len());
        }
        let declared = &self.declared;
        let counts = [
            frame.accepted.values.len(),
            frame.accepted.types.len(),
            frame.locals.len(),
            frame.facts.len(),
            frame.accepted.impls.len(),
            frame.accepted.members.len(),
            frame.accepted.constructors.len(),
            declared.expressions.borrow().len(),
            declared.values.borrow().len(),
            self.settled.iter().map(Vec::len).sum(),
            self.admission_tables().map_or(0, |t| t.nodes.len()),
        ];
        let entries = counts.iter().fold(entries, |n, c| n.saturating_add(*c));
        (bytes, entries)
    }
    #[doc(hidden)]
    pub fn admission_reply(
        &mut self,
        reply: Reply,
        context: &dyn Preparation,
    ) -> Outcome<Report> {
        self.reply_with_context(reply, Some(context))
    }
}
