use super::{Context, Parser};
use crate::{
    ast::{
        syntax::{Error, Expected},
        ExprId, ExprKind, Field, ImplMember, ImportName, Item, ItemKind, Limit,
        Member, Name, TypeParameter,
    },
    token::{Keyword, Kind, Symbol, Token},
};
use alloc::{vec, vec::Vec};

impl Parser {
    pub(super) fn item_start(&mut self) -> bool {
        matches!(
            self.peek(),
            Kind::Kw(Keyword::Use | Keyword::Type | Keyword::Impl)
        )
    }

    pub(super) fn item(&mut self, public: bool) -> Result<Item, Error> {
        let start = self.here().start;
        let kind = match self.peek() {
            Kind::Kw(Keyword::Use) => self.import()?,
            Kind::Kw(Keyword::Type) => self.type_item()?,
            Kind::Kw(Keyword::Impl) if !public => self.impl_item()?,
            _ => return Err(self.expected(Expected::Name)),
        };
        Ok(Item {
            doc: None,
            kind,
            public,
            span: self.since(start),
        })
    }

    /// Import paths, optional aliases, or a flat square-bracket selection.
    fn import(&mut self) -> Result<ItemKind, Error> {
        self.bump();
        let mut names = Vec::new();
        loop {
            let prefix = match self.peek() {
                Kind::Word(word) => {
                    word.strip_suffix('.').and_then(crate::lex::name_parts)
                }
                _ => None,
            };
            if let Some(segments) = prefix {
                let token = self.bump();
                let prefix = Name {
                    segments,
                    span: crate::token::Span {
                        start: token.span.start,
                        end: token.span.end - 1,
                    },
                };
                self.expect(Symbol::LBracket)?;
                self.newlines();
                if self.at(Symbol::RBracket) {
                    return Err(self.expected(Expected::Name));
                }
                let selected = self.list(Symbol::RBracket, |parser| {
                    parser.import_name(Some(&prefix))
                })?;
                if selected.is_empty() {
                    return Err(self.expected(Expected::Name));
                }
                names.extend(selected);
                if word(self.tokens.get(self.position), "as") {
                    return Err(self.expected(Expected::LineEnd));
                }
            } else {
                names.push(self.import_name(None)?);
            }
            if !matches!(self.peek(), Kind::Name(_) | Kind::Word(_)) {
                break;
            }
        }
        if matches!(self.peek(), Kind::Int { .. }) {
            return Err(self.expected(Expected::Name));
        }
        Ok(ItemKind::Use { names })
    }

    fn import_name(
        &mut self,
        prefix: Option<&Name>,
    ) -> Result<ImportName, Error> {
        let name = self.name(false)?;
        let mut segments = Vec::new();
        let mut parts = Vec::new();
        for part in prefix.into_iter().chain(core::iter::once(&name)) {
            let mut start = part.span.start;
            for segment in &part.segments {
                parts.push(crate::token::Span {
                    start,
                    end: start + segment.len(),
                });
                segments.push(segment.clone());
                start += segment.len() + 1;
            }
        }
        let alias = if word(self.tokens.get(self.position), "as") {
            self.bump();
            Some(self.name(true)?)
        } else {
            None
        };
        Ok(ImportName {
            segments,
            span: name.span,
            parts,
            alias,
        })
    }

    /// `name: type` with no value, at file level.
    pub(super) fn declare(&mut self, public: bool) -> Result<Item, Error> {
        let name = self.name(true)?;
        let start = name.span.start;
        self.expect(Symbol::Colon)?;
        let ty = self.annotation()?;
        Ok(Item {
            doc: None,
            kind: ItemKind::Declare { name, ty },
            public,
            span: self.since(start),
        })
    }

    /// `type Name<params>: base { members } where limits`, each part
    /// optional; `type Name<params>` alone is an opaque type.
    fn type_item(&mut self) -> Result<ItemKind, Error> {
        self.bump();
        // Inspect adjacent raw tokens: neither the modifier nor its name crosses LF.
        // `where` already starts limits on an ordinary type named `resource`.
        let resource = word(self.tokens.get(self.position), "resource")
            && matches!(self.tokens.get(self.position + 1), Some(Token { kind: Kind::Name(parts), .. })
                if parts.len() == 1 && parts[0] != "where");
        if resource {
            self.bump();
        }
        let name = self.name(true)?;
        let parameters = self.type_parameters()?;
        let base = if self.eat(Symbol::Colon) {
            Some(self.type_syntax()?)
        } else {
            None
        };
        let members = if self.eat(Symbol::LBrace) {
            Some(self.list(Symbol::RBrace, Self::member)?)
        } else {
            None
        };
        let limits = self.limits()?;
        Ok(ItemKind::Type {
            resource,
            name,
            parameters,
            base,
            members,
            limits,
        })
    }

    /// `where` and its comma list of limits; a `where` that begins the
    /// next line continues the item.
    fn limits(&mut self) -> Result<Vec<Limit>, Error> {
        if self.tokens[self.position].kind == Kind::Newline
            && word(self.tokens.get(self.position + 1), "where")
        {
            self.position += 1;
        }
        self.peek();
        if !word(self.tokens.get(self.position), "where") {
            return Ok(Vec::new());
        }
        self.bump();
        let mut limits = Vec::new();
        loop {
            self.newlines();
            limits.push(self.limit()?);
            if !self.eat(Symbol::Comma) {
                return Ok(limits);
            }
        }
    }

    /// `self.area: F64`, a member limit, or a test.
    fn limit(&mut self) -> Result<Limit, Error> {
        if !self.colon_follows() {
            return self.pipeline(Context::Element).map(Limit::Test);
        }
        let name = self.name(false)?;
        self.expect(Symbol::Colon)?;
        let ty = self.type_syntax()?;
        let span = self.since(name.span.start);
        Ok(Limit::Member { name, ty, span })
    }

    /// `<T, U: Bound>` after a `type` name, when present.
    fn type_parameters(&mut self) -> Result<Vec<TypeParameter>, Error> {
        if !self.eat(Symbol::Less) {
            return Ok(Vec::new());
        }
        let mut defaulted = false;
        self.list(Symbol::Greater, |parser| {
            let name = parser.name(true)?;
            let bound = if parser.eat(Symbol::Colon) {
                Some(parser.type_both()?)
            } else {
                None
            };
            let default = if parser.eat(Symbol::Assign) {
                Some(parser.type_syntax()?)
            } else {
                None
            };
            if defaulted && default.is_none() {
                return Err(parser.expected(Expected::Symbol(Symbol::Assign)));
            }
            defaulted |= default.is_some();
            let span = parser.since(name.span.start);
            Ok(TypeParameter {
                name,
                bound,
                default,
                span,
            })
        })
    }

    /// A field when `pub` or `:` follows the name, else a constructor.
    fn member(&mut self) -> Result<Member, Error> {
        let doc = self.docs(false)?;
        if self.at_keyword(Keyword::Pub) || self.colon_follows() {
            let mut field = self.field()?;
            field.doc = doc;
            return Ok(Member::Field(field));
        }
        let name = self.name(true)?;
        let fields = if self.eat(Symbol::LParen) {
            self.list(Symbol::RParen, Self::field)?
        } else {
            Vec::new()
        };
        let span = self.since(name.span.start);
        Ok(Member::Constructor {
            doc,
            name,
            fields,
            span,
        })
    }

    /// `[pub] name: type [= operand]`.
    fn field(&mut self) -> Result<Field, Error> {
        let start = self.here().start;
        let public = self.keyword(Keyword::Pub);
        let name = self.name(true)?;
        self.expect(Symbol::Colon)?;
        let ty = self.type_syntax()?;
        let default = if self.eat(Symbol::Assign) {
            Some(self.operand(Context::Element)?)
        } else {
            None
        };
        Ok(Field {
            doc: None,
            public,
            name,
            ty,
            default,
            span: self.since(start),
        })
    }

    /// `impl Target { members }`: named members, with or
    /// without a value, and bare arms that are the written constructor.
    fn impl_item(&mut self) -> Result<ItemKind, Error> {
        self.bump();
        let target = self.type_syntax()?;
        let claim = if self.eat(Symbol::Colon) {
            Some(self.type_atom()?)
        } else {
            None
        };
        self.expect(Symbol::LBrace)?;
        let members = self.list(Symbol::RBrace, |parser| {
            let doc = parser.docs(false)?;
            if parser.arm_arrow(Context::Line).is_some() {
                return Ok(ImplMember::Constructor {
                    doc,
                    arm: parser.arm()?,
                });
            }
            let start = parser.here().start;
            let public = parser.keyword(Keyword::Pub);
            let name = parser.name(true)?;
            let annotation = if parser.eat(Symbol::Colon) {
                Some(parser.annotation()?)
            } else {
                None
            };
            let value = if annotation.is_none() || parser.at(Symbol::Assign) {
                parser.expect(Symbol::Assign)?;
                parser.skip_newline();
                Some(parser.member_value()?)
            } else {
                None
            };
            Ok(ImplMember::Named {
                doc,
                public,
                name,
                annotation,
                value,
                span: parser.since(start),
            })
        })?;
        Ok(ItemKind::Impl {
            target,
            claim,
            members,
        })
    }

    /// A member's value inside a comma list: one arm, or a non-arm line.
    /// Several arms take their own brackets, as in any list element.
    fn member_value(&mut self) -> Result<ExprId, Error> {
        if self.arm_arrow(Context::Line).is_some() {
            let arm = self.arm()?;
            let span = arm.span;
            return Ok(self.expression(ExprKind::Arms(vec![arm]), span));
        }
        self.line(Context::Element)
    }

    pub(super) fn colon_follows(&mut self) -> bool {
        self.peek();
        matches!(self.tokens[self.position].kind, Kind::Name(_))
            && self
                .tokens
                .get(self.position + 1)
                .is_some_and(|token| token.kind == Kind::Symbol(Symbol::Colon))
    }

    fn at_keyword(&mut self, keyword: Keyword) -> bool {
        *self.peek() == Kind::Kw(keyword)
    }
}

/// Whether a token is the one-segment name `text`, a word of an item.
fn word(token: Option<&Token>, text: &str) -> bool {
    token.is_some_and(|token| {
        matches!(&token.kind, Kind::Name(parts) if parts.len() == 1 && parts[0] == text)
    })
}
