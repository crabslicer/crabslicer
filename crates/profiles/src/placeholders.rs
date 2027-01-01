// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PlaceholderParser.cpp, Flow.cpp

//! The small language inside the G-code of profiles: `M104 S{nozzle_temperature_initial_layer[0]}`, or the older
//! `[layer_z]`. It has expressions, conditions and variables, but no loops, so that it always ends.
//!
//! What it says is read and carried out at the same time. A branch that is not taken is read too, for mistakes in how
//! it is written, but nothing in it is looked up or calculated.

use std::collections::BTreeMap;
use std::fmt;

use crabslicer_gcode::general;
use regex_lite::{Captures, Regex};

use crate::definitions::{Kind, definition};
use crate::text::{escape, leading_number};
use crate::value::{Item, Settings, Value};

type Found<T> = Result<T, PlaceholderError>;

/// How deep brackets and conditions may go into each other.
const DEEPEST: usize = 100;
const EPSILON: f64 = 1e-4;
const TOO_EARLY: &str = "this is only known once all G-code is there, and cannot be calculated with or compared";

/// Puts what was found into its replacement: `$1` for the first group, `$&` for all of it.
fn expanded(replacement: &str, found: &Captures, text: &str) -> String {
    let group = |index: usize| found.get(index).map_or("", |group| group.as_str());
    let (start, end) = found.get(0).map_or((0, 0), |all| (all.start(), all.end()));
    let mut expanded = String::new();
    let mut rest = replacement;

    while let Some(place) = rest.find('$') {
        expanded.push_str(&rest[..place]);
        rest = &rest[place + 1..];
        let digits = rest.bytes().take(2).take_while(u8::is_ascii_digit).count();

        let (length, value) = match rest.chars().next() {
            Some('$') => (1, "$"),
            Some('&') => (1, group(0)),
            Some('`') => (1, &text[..start]),
            Some('\'') => (1, &text[end..]),
            _ if digits > 0 => (digits, group(rest[..digits].parse().unwrap_or(usize::MAX))),
            _ => (0, "$"),
        };

        expanded.push_str(value);
        rest = &rest[length..];
    }

    expanded + rest
}

/// Where G-code of a profile could not be understood.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceholderError {
    /// Counted from one.
    pub line: usize,
    pub column: usize,
    pub problem: String,
}

impl fmt::Display for PlaceholderError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "line {}, column {}: {}", self.line, self.column, self.problem)
    }
}

impl std::error::Error for PlaceholderError {}

/// Something that has a name, besides the settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    kind: Kind,
    is_list: bool,
    value: Value,

    /// Only there when all G-code is. What it is now stands in its place.
    is_known_later: bool,
}

impl Variable {
    fn new(kind: Kind, item: Item) -> Self {
        Self { kind, is_list: false, value: item.into(), is_known_later: false }
    }

    /// What is only known once the G-code is there can be written into it, but not be calculated with.
    pub(crate) fn known_later(stand_in: &str) -> Self {
        Self { is_known_later: true, ..stand_in.into() }
    }

    pub(crate) fn of_setting(settings: &Settings, key: &str) -> Option<Self> {
        let definition = definition(key)?;
        let value = settings.get(key)?.clone();

        Some(Self { kind: definition.kind, is_list: definition.is_list, value, is_known_later: false })
    }

    /// The first of a list.
    pub(crate) fn first(&self) -> Self {
        Self { is_list: false, value: self.value.items().first().cloned().unwrap_or(Item::Nil).into(), ..*self }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn is_list(&self) -> bool {
        self.is_list
    }

    /// As a setting of its kind is written.
    pub fn to_text(&self) -> String {
        self.value.to_text_as(self.kind, self.is_list, &[])
    }

    pub fn number(&self, index: usize) -> Option<f64> {
        if let Some(Item::Number(number)) = self.value.items().get(index) { Some(*number) } else { None }
    }
}

impl From<f64> for Variable {
    fn from(value: f64) -> Self {
        Self::new(Kind::Float, Item::Number(value))
    }
}

impl From<i32> for Variable {
    fn from(value: i32) -> Self {
        Self::new(Kind::Int, Item::Int(value))
    }
}

impl From<bool> for Variable {
    fn from(value: bool) -> Self {
        Self::new(Kind::Bool, Item::Bool(value))
    }
}

impl From<&str> for Variable {
    fn from(value: &str) -> Self {
        Self::new(Kind::Text, Item::Text(value.to_owned()))
    }
}

impl From<[f64; 2]> for Variable {
    fn from(value: [f64; 2]) -> Self {
        Self::new(Kind::Point, Item::Point(value))
    }
}

impl<T: Copy> From<&[T]> for Variable
where
    Variable: From<T>,
{
    /// A list must not be empty, or its kind would not be known.
    fn from(values: &[T]) -> Self {
        let mut variables = values.iter().map(|&value| Self::from(value));
        let mut list = variables.next().unwrap_or_else(|| Self::new(Kind::Float, Item::Nil));
        list.is_list = true;

        if values.is_empty() {
            list.value = Value::default();
        }

        for variable in variables {
            list.value.items_mut().extend(variable.value.items().iter().cloned());
        }

        list
    }
}

/// What the G-code of a print keeps from one piece to the next.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    /// What a piece may change, such as `position`, and who prints has to look at.
    pub outputs: BTreeMap<String, Variable>,
    globals: BTreeMap<String, Variable>,

    /// Always counts the same way, so that the same print gives the same G-code.
    random: u64,
}

impl Memory {
    /// Between zero and one.
    fn random(&mut self) -> f64 {
        self.random = self.random.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.random;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);

        ((mixed ^ (mixed >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Fills in the G-code of profiles.
#[derive(Clone, Debug, Default)]
pub struct Placeholders {
    pub settings: Settings,

    /// Known for all of the print. They go before settings of the same name.
    pub values: BTreeMap<String, Variable>,
}

impl Placeholders {
    pub fn new(settings: Settings) -> Self {
        Self { settings, values: BTreeMap::new() }
    }

    pub fn set(&mut self, name: &str, value: impl Into<Variable>) {
        self.values.insert(name.to_owned(), value.into());
    }

    /// Fills in a piece of G-code. `here` are values for this piece alone, and go before all others.
    pub fn fill(
        &self,
        template: &str,
        filament: usize,
        here: &BTreeMap<String, Variable>,
        memory: &mut Memory,
    ) -> Found<String> {
        let mut reader = Reader::new(self, template, filament, here, Some(memory));
        // Space at the start is left out, but not after it.
        reader.skip_space();
        let filled = reader.text_block()?;

        if reader.position < template.len() { Err(reader.error("this belongs to no {if}")) } else { Ok(filled) }
    }

    /// Whether a condition holds, such as that of a filament for the printers it goes with.
    pub fn is_true(&self, condition: &str) -> Found<bool> {
        let here = BTreeMap::new();
        let mut reader = Reader::new(self, condition, 0, &here, None);
        let start = reader.position;
        let result = reader.condition(start)?;
        reader.skip_space();

        if reader.position < condition.len() { Err(reader.error("nothing more was expected")) } else { Ok(result) }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    /// In a branch that is not taken.
    None,
    Bool(bool),
    Int(i32),
    Number(f64),
    Text(String),

    /// Text that is not known yet, or has such text in it.
    Later(String, Extent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Extent {
    All,
    Part,
}

impl Expr {
    fn to_text(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Bool(value) => value.to_string(),
            Self::Int(value) => value.to_string(),
            Self::Number(value) => general(*value),
            Self::Text(text) | Self::Later(text, _) => text.clone(),
        }
    }

    fn number(&self) -> Option<f64> {
        match self {
            Self::Int(value) => Some((*value).into()),
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    fn integer(&self) -> Option<i32> {
        match self {
            Self::Int(value) => Some(*value),
            Self::Number(value) => Some(*value as i32),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Settings and the like, which cannot be changed.
    Given,
    Output,
    Global,
    Local,
}

/// A variable, or one value of a list.
struct Reference {
    name: String,

    /// `None` in a branch that is not taken.
    scope: Option<Scope>,
    index: Option<usize>,
    at: usize,
}

/// What a name stands for.
struct View<'a> {
    kind: Kind,
    is_list: bool,
    names: &'a [(&'static str, i32)],
    items: &'a [Item],
    is_known_later: bool,
}

impl<'a> From<&'a Variable> for View<'a> {
    fn from(variable: &'a Variable) -> Self {
        let Variable { kind, is_list, ref value, is_known_later } = *variable;

        Self { kind, is_list, names: &[], items: value.items(), is_known_later }
    }
}

/// What a variable is given.
enum Assigned {
    One(Expr, usize),
    List(Vec<(Expr, usize)>),

    /// So many times the same.
    Repeated(usize, Expr, usize),
    Copy(Reference),
}

const KEYWORDS: [&str; 28] = [
    "regex_replace",
    "and",
    "digits",
    "zdigits",
    "empty",
    "if",
    "int",
    "is_nil",
    "local",
    "else",
    "elsif",
    "endif",
    "false",
    "global",
    "interpolate_table",
    "min",
    "max",
    "random",
    "filament_change",
    "repeat",
    "round",
    "floor",
    "ceil",
    "not",
    "one_of",
    "or",
    "size",
    "true",
];

struct Reader<'a> {
    context: &'a Placeholders,
    here: &'a BTreeMap<String, Variable>,
    memory: Option<&'a mut Memory>,
    locals: BTreeMap<String, Variable>,
    filament: usize,
    text: &'a str,
    position: usize,

    /// How many branches that are not taken this is in.
    skipped: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    fn new(
        context: &'a Placeholders,
        text: &'a str,
        filament: usize,
        here: &'a BTreeMap<String, Variable>,
        memory: Option<&'a mut Memory>,
    ) -> Self {
        Self { context, here, memory, locals: BTreeMap::new(), filament, text, position: 0, skipped: 0, depth: 0 }
    }

    fn error_at(&self, at: usize, problem: impl Into<String>) -> PlaceholderError {
        let before = &self.text[..at.min(self.text.len())];
        let line_start = before.rfind('\n').map_or(0, |index| index + 1);

        PlaceholderError {
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
            problem: problem.into(),
        }
    }

    fn error(&self, problem: impl Into<String>) -> PlaceholderError {
        self.error_at(self.position, problem)
    }

    fn is_skipping(&self) -> bool {
        self.skipped > 0
    }

    // What the text consists of.

    fn rest(&self) -> &'a str {
        &self.text[self.position..]
    }

    fn skip_space(&mut self) {
        self.position = self.text.len() - self.rest().trim_start_matches([' ', '\t', '\r', '\n']).len();
    }

    fn take(&mut self, symbol: &str) -> bool {
        self.skip_space();
        let is_here = self.rest().starts_with(symbol);

        if is_here {
            self.position += symbol.len();
        }

        is_here
    }

    fn expect(&mut self, symbol: &str) -> Found<()> {
        if self.take(symbol) { Ok(()) } else { Err(self.error(format!("“{symbol}” was expected"))) }
    }

    /// The word that comes next, be it a name or not. Empty when there is none.
    fn peek_word(&mut self) -> &'a str {
        self.skip_space();
        let rest = self.rest();
        let end = rest.find(|letter: char| !letter.is_ascii_alphanumeric() && letter != '_').unwrap_or(rest.len());

        if rest.starts_with(|letter: char| letter.is_ascii_digit()) { "" } else { &rest[..end] }
    }

    fn take_word(&mut self, word: &str) -> bool {
        let is_here = self.peek_word() == word;

        if is_here {
            self.position += word.len();
        }

        is_here
    }

    fn take_name(&mut self) -> Option<&'a str> {
        let word = self.peek_word();

        if word.is_empty() || KEYWORDS.contains(&word) {
            return None;
        }

        self.position += word.len();

        Some(word)
    }

    /// What is between two of the same mark, with the marks before what is escaped.
    fn take_quoted(&mut self, mark: char) -> Found<Option<&'a str>> {
        let start = self.position;

        if !self.rest().starts_with(mark) {
            return Ok(None);
        }

        let mut letters = self.rest().char_indices().skip(1);

        while let Some((index, letter)) = letters.next() {
            if letter == '\\' {
                letters.next();
            } else if letter == mark {
                self.position += index + mark.len_utf8();

                return Ok(Some(&self.text[start + 1..start + index]));
            }
        }

        Err(self.error(format!("the closing {mark} is missing")))
    }

    fn deeper<T>(&mut self, read: impl FnOnce(&mut Self) -> Found<T>) -> Found<T> {
        if self.depth >= DEEPEST {
            return Err(self.error("brackets or conditions are too deep in each other"));
        }

        self.depth += 1;
        let result = read(self);
        self.depth -= 1;

        result
    }

    // Text and conditions.

    /// Text with things to fill in, up to the end or to an `{else}` or `{endif}` of a condition around it.
    fn text_block(&mut self) -> Found<String> {
        self.deeper(|this| {
            let mut filled = String::new();

            loop {
                let end = this.rest().find(['[', '{']).unwrap_or(this.rest().len());
                filled.push_str(&this.rest()[..end]);
                this.position += end;

                if this.rest().is_empty() {
                    return Ok(filled);
                }

                let start = this.position;
                this.position += 1;

                if this.text.as_bytes()[start] == b'[' {
                    filled.push_str(&this.old_reference()?);
                    this.expect("]")?;
                    continue;
                }

                if this.take("}") {
                    continue;
                }

                let Some(text) = this.statements(&["}"])? else {
                    this.position = start;

                    return Ok(filled);
                };

                filled.push_str(&text);
                this.expect("}")?;
            }
        })
    }

    /// `None` when there is none at all.
    fn statements(&mut self, ends: &[&str]) -> Found<Option<String>> {
        let mut filled = String::new();
        let mut is_any = false;

        loop {
            if self.take_word("if") {
                filled.push_str(&self.deeper(Self::choice)?);
            } else if let Some(text) = self.statement()? {
                filled.push_str(&text);

                let is_end = |this: &mut Self, end: &&str| {
                    this.skip_space();

                    if *end == "}" { this.rest().starts_with('}') } else { this.peek_word() == *end }
                };

                if !self.take(";") && !ends.iter().any(|end| is_end(self, end)) {
                    return Err(self.error("“;” was expected"));
                }
            } else if !self.take(";") {
                return Ok(is_any.then_some(filled));
            }

            is_any = true;
        }
    }

    /// Everything from after `if` to `endif`.
    fn choice(&mut self) -> Found<String> {
        let mut chosen = None;
        let mut is_first = true;

        loop {
            let is_else = !is_first && self.take_word("else");

            if !is_first && !is_else && !self.take_word("elsif") {
                break;
            }

            is_first = false;

            let is_met = if is_else {
                true
            } else {
                self.skip_space();
                let start = self.position;

                self.condition(start)?
            };

            let is_taken = is_met && chosen.is_none() && !self.is_skipping();
            self.skipped += usize::from(!is_taken);

            let text = if self.take("}") {
                let text = self.text_block()?;
                self.expect("{")?;

                text
            } else {
                if !is_else && !self.take_word("then") {
                    return Err(self.error("“}” or “then” was expected"));
                }

                let ends = if is_else { &["endif"][..] } else { &["elsif", "else", "endif"] };

                self.statements(ends)?.unwrap_or_default()
            };

            self.skipped -= usize::from(!is_taken);

            if is_taken {
                chosen = Some(text);
            }

            if is_else {
                break;
            }
        }

        if !self.take_word("endif") {
            return Err(self.error("“endif” was expected"));
        }

        Ok(chosen.unwrap_or_default())
    }

    fn statement(&mut self) -> Found<Option<String>> {
        self.skip_space();
        let start = self.position;
        let is_global = self.take_word("global");

        if is_global || self.take_word("local") {
            let at = self.position;
            let name = self.take_name().ok_or_else(|| self.error("a name was expected"))?;
            self.expect("=")?;
            self.declare(name, if is_global { Scope::Global } else { Scope::Local }, at)?;

            return Ok(Some(String::new()));
        }

        if let Some(target) = self.reference()? {
            // Two of them are no assignment either, but OrcaSlicer does not see that here.
            if self.take("=") {
                let value = self.assigned(self.is_list(&target))?;
                self.assign(&target, value)?;

                return Ok(Some(String::new()));
            }

            self.position = start;
        }

        Ok(self.expression()?.map(|value| value.to_text()))
    }

    // Variables.

    fn given(&self, name: &str) -> Option<View<'_>> {
        if let Some(variable) = self.here.get(name).or_else(|| self.context.values.get(name)) {
            return Some(variable.into());
        }

        let value = self.context.settings.get(name)?;
        let definition = definition(name)?;

        Some(View {
            kind: definition.kind,
            is_list: definition.is_list,
            names: &definition.names,
            items: value.items(),
            is_known_later: false,
        })
    }

    fn own(&self, scope: Scope) -> Option<&BTreeMap<String, Variable>> {
        match scope {
            Scope::Given => None,
            Scope::Local => Some(&self.locals),
            Scope::Output => self.memory.as_ref().map(|memory| &memory.outputs),
            Scope::Global => self.memory.as_ref().map(|memory| &memory.globals),
        }
    }

    fn own_mut(&mut self, scope: Scope) -> Option<&mut BTreeMap<String, Variable>> {
        match scope {
            Scope::Given => None,
            Scope::Local => Some(&mut self.locals),
            Scope::Output => self.memory.as_mut().map(|memory| &mut memory.outputs),
            Scope::Global => self.memory.as_mut().map(|memory| &mut memory.globals),
        }
    }

    fn scope_of(&self, name: &str) -> Option<Scope> {
        if self.given(name).is_some() {
            return Some(Scope::Given);
        }

        let has = |scope: &Scope| self.own(*scope).is_some_and(|variables| variables.contains_key(name));

        [Scope::Output, Scope::Global, Scope::Local].into_iter().find(has)
    }

    fn view(&self, reference: &Reference) -> Option<View<'_>> {
        match reference.scope? {
            Scope::Given => self.given(&reference.name),
            scope => self.own(scope)?.get(&reference.name).map(View::from),
        }
    }

    fn is_list(&self, reference: &Reference) -> bool {
        self.view(reference).is_some_and(|view| view.is_list)
    }

    /// The older way to fill in a value: `[name]`, `[name_0]` or `[name[other]]`.
    fn old_reference(&mut self) -> Found<String> {
        self.skip_space();
        let at = self.position;
        let name = self.take_name().ok_or_else(|| self.error("a name was expected"))?;

        let chosen_by = if self.take("[") {
            let index = self.take_name().ok_or_else(|| self.error("a name was expected"))?;
            self.expect("]")?;

            Some(index)
        } else {
            None
        };

        if self.is_skipping() {
            return Ok(String::new());
        }

        let unknown = || self.error_at(at, format!("there is no “{name}”"));

        let (view, index) = if let Some(chosen_by) = chosen_by {
            let view = self.given(name).or_else(|| self.given(name.strip_suffix('_')?)).ok_or_else(unknown)?;
            let index = self.given(chosen_by).ok_or_else(|| self.error_at(at, format!("there is no “{chosen_by}”")))?;

            match index.items {
                _ if !view.is_list => return Err(self.error_at(at, "this is no list")),
                [Item::Int(index)] if !(index.is_negative()) => (view, *index as usize),
                _ => return Err(self.error_at(at, "a list needs a whole number")),
            }
        } else if let Some(view) = self.given(name) {
            (view, self.filament)
        } else {
            let (list, index) = name.rsplit_once('_').ok_or_else(unknown)?;
            let view = self.given(list).ok_or_else(unknown)?;

            if !view.is_list {
                return Err(self.error_at(at, format!("“{list}” is no list")));
            }

            (view, index.parse().map_err(|_| unknown())?)
        };

        let item = if view.is_list { view.items.get(index).or(view.items.first()) } else { view.items.first() };

        match item {
            None => Err(self.error_at(at, "this list is empty")),
            Some(Item::Nil) => Err(self.error_at(at, "this has no value")),
            Some(Item::Text(text)) if !view.is_list => Ok(escape(text)),
            Some(item) => Ok(item.to_text_with(view.names, view.is_list)),
        }
    }

    /// A name, and which value of the list, if it says so.
    fn reference(&mut self) -> Found<Option<Reference>> {
        self.skip_space();
        let at = self.position;
        let Some(name) = self.take_name() else { return Ok(None) };
        let mut reference = Reference { name: name.to_owned(), scope: None, index: None, at };

        if !self.is_skipping() {
            let unknown = || self.error_at(at, format!("there is no “{name}”"));
            reference.scope = Some(self.scope_of(name).ok_or_else(unknown)?);
        }

        if self.take("[") {
            self.skip_space();
            let at = self.position;
            let index = self.deeper(|this| this.sum())?.ok_or_else(|| self.error("a number was expected"))?;
            self.expect("]")?;

            match index {
                Expr::None => (),
                // Some profiles write an index for what is no list. Below zero is the first.
                Expr::Int(index) if self.is_list(&reference) => reference.index = Some(index.max(0) as usize),
                Expr::Int(_) => (),
                _ => return Err(self.error_at(at, "a list needs a whole number")),
            }
        }

        Ok(Some(reference))
    }

    fn required_reference(&mut self) -> Found<Reference> {
        self.reference()?.ok_or_else(|| self.error("a name was expected"))
    }

    fn value_of(&self, reference: &Reference) -> Found<Expr> {
        let Some(view) = self.view(reference) else { return Ok(Expr::None) };
        let error = |problem: &str| self.error_at(reference.at, problem);

        // The filaments are numbered from one here.
        let extruder = match self.given("filament_map").and_then(|map| map.items.get(self.filament)) {
            Some(Item::Int(number @ 1..)) => *number as usize - 1,
            _ => self.filament,
        };

        // What filaments may replace has a value for each of them by now.
        let is_of_filament =
            definition(&format!("filament_{}", reference.name)).is_some_and(|own| own.overrides_printer());

        let usual = if is_of_filament { self.filament } else { extruder };

        let index = match reference.index {
            Some(index) => index,
            None if view.is_list && !matches!(view.kind, Kind::Float | Kind::FloatOrPercent) => {
                return Err(error("this is a list, and which value is not said"));
            }
            None if view.items.len() == 1 => 0,
            None => usual,
        };

        let index = if index < view.items.len() { index } else { 0 };
        let item = view.items.get(index).ok_or_else(|| error("this list is empty"))?;

        if view.kind == Kind::FloatOrPercent && reference.name.ends_with("line_width") {
            return self.line_width(&reference.name, reference.at).map(Expr::Number);
        }

        Ok(match item {
            Item::Nil => return Err(error("this has no value")),
            Item::Percent(percent) if view.kind == Kind::FloatOrPercent => {
                Expr::Number(self.share(&reference.name, *percent, index, reference.at)?)
            }
            Item::Number(number) | Item::Percent(number) => Expr::Number(*number),
            Item::Int(value) => Expr::Int(*value),
            Item::Bool(value) => Expr::Bool(*value),
            Item::Text(text) if view.is_known_later => Expr::Later(text.clone(), Extent::All),
            Item::Text(text) => Expr::Text(text.clone()),
            Item::Choice(value) if view.is_list => Expr::Int(*value),
            Item::Point([x, y]) if view.is_list => Expr::Text(format!("[{}, {}]", general(*x), general(*y))),
            Item::Choice(_) | Item::Point(_) => Expr::Text(item.to_text_with(view.names, false)),
            Item::Point3(_) | Item::Points(_) | Item::Ints(_) => return Err(error("this cannot be written as text")),
        })
    }

    /// What a percentage of another setting comes to, which may be a percentage itself.
    fn share(&self, name: &str, percent: f64, index: usize, at: usize) -> Found<f64> {
        let mut share = percent * 0.01;
        let mut of = definition(name).and_then(|definition| definition.percent_of);

        loop {
            let parent = of.and_then(|name| Some((name, self.given(name)?)));

            let (name, view) =
                parent.ok_or_else(|| self.error_at(at, "it is not known what this is a percentage of"))?;

            if name.ends_with("line_width") {
                return Ok(share * self.line_width(name, at)?);
            }

            match view.items.get(index).or(view.items.first()) {
                Some(Item::Number(number)) => return Ok(share * number),
                Some(Item::Percent(percent)) if view.kind == Kind::FloatOrPercent => share = share * percent * 0.01,
                _ => (),
            }

            of = definition(name).and_then(|definition| definition.percent_of);
        }
    }

    /// Zero stands for the usual width of all lines, and there for one that goes with the nozzle.
    fn line_width(&self, name: &str, at: usize) -> Found<f64> {
        let missing = |name: &str| self.error_at(at, format!("this needs “{name}”, which is not known"));

        let first =
            |name: &str| self.given(name).and_then(|view| view.items.first().cloned()).ok_or_else(|| missing(name));

        let nozzle = match self.given("nozzle_diameter").map(|view| view.items) {
            Some(nozzles) => match nozzles.get(self.filament).or(nozzles.first()) {
                Some(Item::Number(nozzle)) => *nozzle as f32,
                _ => return Err(missing("nozzle_diameter")),
            },
            None => return Err(missing("nozzle_diameter")),
        };

        let of_nozzle = |item: &Item| match item {
            Item::Percent(percent) => f64::from(nozzle) * percent / 100.0,
            Item::Number(number) => *number,
            _ => 0.0,
        };

        let mut name = name;
        let mut width = first(name)?;

        if name == "bridge_line_width" {
            if of_nozzle(&width) > 0.0 {
                return Ok(of_nozzle(&width));
            }

            name = "internal_solid_infill_line_width";
            width = first(name)?;
        }

        if matches!(width, Item::Number(0.0) | Item::Percent(0.0)) {
            width = first("line_width")?;
        }

        if width != Item::Number(0.0) {
            return Ok(of_nozzle(&width));
        }

        let is_thin = matches!(name, "top_surface_line_width" | "support_line_width");

        Ok(if is_thin { nozzle } else { 1.125 * nozzle }.into())
    }

    /// The right side of `=`.
    fn assigned(&mut self, may_copy: bool) -> Found<Assigned> {
        self.skip_space();
        let start = self.position;

        if self.take("(") {
            let mut list = Vec::new();

            if !self.take(")") {
                loop {
                    self.skip_space();
                    let at = self.position;
                    list.push((self.required_expression()?, at));

                    if !self.take(",") {
                        self.expect(")")?;
                        break;
                    }
                }
            }

            return Ok(Assigned::List(list));
        }

        if may_copy && let Some(source) = self.reference()? {
            if source.index.is_none() && self.is_list(&source) {
                return Ok(Assigned::Copy(source));
            }

            self.position = start;
        }

        if self.take_word("repeat") {
            self.expect("(")?;
            self.skip_space();
            let at = self.position;
            let count = self.sum()?.ok_or_else(|| self.error("a number was expected"))?;
            self.expect(",")?;
            let value = self.required_expression()?;
            self.expect(")")?;

            return match count {
                Expr::None => Ok(Assigned::Repeated(0, value, at)),
                // More than any list needs would only take up memory.
                Expr::Int(count @ 0..=10_000) => Ok(Assigned::Repeated(count as usize, value, at)),
                _ => Err(self.error_at(at, "this is no number of times")),
            };
        }

        Ok(Assigned::One(self.required_expression()?, start))
    }

    /// Makes a variable, or gives a new value to one that is there already.
    fn declare(&mut self, name: &str, scope: Scope, at: usize) -> Found<()> {
        let is_known = |this: &Self, scope| this.own(scope).is_some_and(|variables| variables.contains_key(name));
        let other = if scope == Scope::Global { Scope::Local } else { Scope::Global };

        if !self.is_skipping() {
            if self.given(name).is_some() || is_known(self, Scope::Output) || is_known(self, other) {
                return Err(self.error_at(at, format!("there is a “{name}” already")));
            }

            if self.own(scope).is_none() {
                return Err(self.error_at(at, "variables are not possible here"));
            }
        }

        let is_new = !is_known(self, scope);
        let target = Reference { name: name.to_owned(), scope: Some(scope), index: None, at };
        let value = self.assigned(is_new || self.is_list(&target))?;

        if self.is_skipping() {
            return Ok(());
        }

        if !is_new {
            return self.assign(&target, value);
        }

        let variable = match value {
            Assigned::One(value, _) => self.variable(value, at)?,
            Assigned::Repeated(count, value, _) => {
                let one = self.variable(value, at)?;
                let items = vec![one.value.items()[0].clone(); count];

                Variable { is_list: true, value: items.into(), ..one }
            }
            Assigned::Copy(source) => self.copied(&source)?,
            Assigned::List(list) => {
                let is_text = list.iter().any(|(value, _)| matches!(value, Expr::Text(_) | Expr::Later(..)));
                let is_bool = list.iter().any(|(value, _)| matches!(value, Expr::Bool(_)));
                let is_number = list.iter().any(|(value, _)| matches!(value, Expr::Number(_)));

                let kind = match list.is_empty() {
                    true => return Err(self.error_at(at, "an empty list does not say what it is a list of")),
                    _ if is_text => Kind::Text,
                    _ if is_bool => Kind::Bool,
                    _ if is_number => Kind::Float,
                    _ => Kind::Int,
                };

                Variable {
                    kind,
                    is_list: true,
                    value: self.items(kind, &list)?.into(),
                    is_known_later: list.iter().any(|(value, _)| matches!(value, Expr::Later(..))),
                }
            }
        };

        if let Some(variables) = self.own_mut(scope) {
            variables.insert(name.to_owned(), variable);
        }

        Ok(())
    }

    fn variable(&self, value: Expr, at: usize) -> Found<Variable> {
        Ok(match value {
            Expr::None => return Err(self.error_at(at, "this has no value")),
            Expr::Bool(value) => value.into(),
            Expr::Int(value) => value.into(),
            Expr::Number(value) => value.into(),
            Expr::Text(text) => text.as_str().into(),
            Expr::Later(text, _) => Variable::known_later(&text),
        })
    }

    fn copied(&self, source: &Reference) -> Found<Variable> {
        let error = |problem: &str| self.error_at(source.at, problem);
        let view = self.view(source).ok_or_else(|| error("this is not known"))?;

        if view.items.iter().all(|item| *item == Item::Nil) {
            return Err(error("this has no value"));
        }

        let (kind, items) = match view.kind {
            Kind::Float | Kind::Int | Kind::Text | Kind::Bool => (view.kind, view.items.to_vec()),
            Kind::Percent => {
                let number =
                    |item: &Item| if let Item::Percent(value) = item { Item::Number(*value) } else { Item::Nil };

                (Kind::Float, view.items.iter().map(number).collect())
            }
            _ => return Err(error("a list of this kind cannot be copied")),
        };

        Ok(Variable { kind, is_list: true, value: items.into(), is_known_later: view.is_known_later })
    }

    /// Values as a variable of this kind has them.
    fn items(&self, kind: Kind, values: &[(Expr, usize)]) -> Found<Vec<Item>> {
        let item = |(value, at): &(Expr, usize)| {
            let item = match (kind, value) {
                (Kind::Float, value) => value.number().map(Item::Number),
                (Kind::Percent, value) => value.number().map(Item::Percent),
                (Kind::Int, value) => value.integer().map(Item::Int),
                (Kind::Bool, Expr::Bool(value)) => Some(Item::Bool(*value)),
                (Kind::Text, value) => Some(Item::Text(value.to_text())),
                _ => None,
            };

            item.ok_or_else(|| self.error_at(*at, "a value of this kind does not go into that variable"))
        };

        values.iter().map(item).collect()
    }

    fn assign(&mut self, target: &Reference, value: Assigned) -> Found<()> {
        let Some(scope) = target.scope.filter(|_| !self.is_skipping()) else { return Ok(()) };
        let error = |problem: &str| self.error_at(target.at, problem);

        if scope == Scope::Given {
            return Err(error("this cannot be changed"));
        }

        let view = self.view(target).ok_or_else(|| error("this is not known"))?;
        let (kind, is_list, count) = (view.kind, view.is_list, view.items.len());

        let is_later = |value: &Expr| matches!(value, Expr::Later(..));

        let is_known_later = match &value {
            Assigned::One(value, _) | Assigned::Repeated(_, value, _) => is_later(value),
            Assigned::List(list) => list.iter().any(|(value, _)| is_later(value)),
            Assigned::Copy(source) => self.view(source).is_some_and(|view| view.is_known_later),
        };

        let items = match value {
            Assigned::One(value, at) if is_list => {
                let index = target.index.ok_or_else(|| error("this is a list, and which value is not said"))?;

                if index >= count {
                    return Err(error("the list is shorter than this"));
                }

                let item = self.items(kind, &[(value, at)])?.remove(0);

                if let Some(variable) = self.own_mut(scope).and_then(|variables| variables.get_mut(&target.name)) {
                    variable.value.items_mut()[index] = item;
                    variable.is_known_later |= is_known_later;
                }

                return Ok(());
            }
            Assigned::One(value, at) => self.items(kind, &[(value, at)])?,
            Assigned::List(list) if is_list || list.len() == 1 => self.items(kind, &list)?,
            Assigned::Repeated(times, value, at) if is_list => {
                let item = self.items(kind, &[(value, at)])?.remove(0);

                vec![item; times]
            }
            Assigned::Copy(source) if is_list => {
                let copy = self.copied(&source)?;

                if copy.kind != kind || !self.is_list(&source) {
                    return Err(error("these are lists of different kinds"));
                }

                copy.value.items().to_vec()
            }
            _ => return Err(error("this is no list")),
        };

        if let Some(variable) = self.own_mut(scope).and_then(|variables| variables.get_mut(&target.name)) {
            variable.value = items.into();
            variable.is_known_later = is_known_later;
        }

        Ok(())
    }

    // Expressions. `None` is that there is none here, which is no mistake yet.

    fn required_expression(&mut self) -> Found<Expr> {
        self.expression()?.ok_or_else(|| self.error("a value was expected"))
    }

    /// An expression that is true or false. In a branch that is not taken it is false.
    fn condition(&mut self, at: usize) -> Found<bool> {
        match self.required_expression()? {
            Expr::Bool(value) => Ok(value),
            Expr::None => Ok(false),
            Expr::Later(..) => Err(self.error_at(at, TOO_EARLY)),
            _ => Err(self.error_at(at, "this is neither true nor false")),
        }
    }

    fn expression(&mut self) -> Found<Option<Expr>> {
        self.deeper(|this| {
            this.skip_space();
            let at = this.position;
            let Some(value) = this.any_of()? else { return Ok(None) };

            if !this.take("?") {
                return Ok(Some(value));
            }

            let is_met = match value {
                Expr::Bool(value) => value,
                Expr::None => false,
                Expr::Later(..) => return Err(this.error_at(at, TOO_EARLY)),
                _ => return Err(this.error_at(at, "this is neither true nor false")),
            };

            let yes = this.branch(is_met)?;
            this.expect(":")?;
            let no = this.branch(!is_met)?;

            Ok(Some(if is_met { yes } else { no }))
        })
    }

    fn branch(&mut self, is_taken: bool) -> Found<Expr> {
        self.skipped += usize::from(!is_taken);
        let value = self.required_expression()?;
        self.skipped -= usize::from(!is_taken);

        Ok(value)
    }

    /// Reads values between operators, and joins them from left to right.
    fn chain(
        &mut self,
        next: impl Fn(&mut Self) -> Found<Option<Expr>>,
        operator: impl Fn(&mut Self) -> Option<&'static str>,
        join: impl Fn(&Self, Expr, &str, Expr, usize) -> Found<Expr>,
    ) -> Found<Option<Expr>> {
        self.skip_space();
        let at = self.position;
        let Some(mut left) = next(self)? else { return Ok(None) };

        while let Some(symbol) = operator(self) {
            let right = next(self)?.ok_or_else(|| self.error("a value was expected"))?;

            left = if left == Expr::None { left } else { join(self, left, symbol, right, at)? };
        }

        Ok(Some(left))
    }

    fn one_symbol(&mut self, symbols: &[&'static str]) -> Option<&'static str> {
        symbols.iter().copied().find(|symbol| self.take(symbol))
    }

    fn any_of(&mut self) -> Found<Option<Expr>> {
        let join = |this: &Self, left, _: &str, right, at| match (left, right) {
            (Expr::Bool(left), Expr::Bool(right)) => Ok(Expr::Bool(left || right)),
            (Expr::Later(..), _) | (_, Expr::Later(..)) => Err(this.error_at(at, TOO_EARLY)),
            _ => Err(this.error_at(at, "“or” goes between what is true or false")),
        };

        self.chain(Self::all_of, |this| (this.take_word("or") || this.take("||")).then_some("or"), join)
    }

    fn all_of(&mut self) -> Found<Option<Expr>> {
        let join = |this: &Self, left, _: &str, right, at| match (left, right) {
            (Expr::Bool(left), Expr::Bool(right)) => Ok(Expr::Bool(left && right)),
            (Expr::Later(..), _) | (_, Expr::Later(..)) => Err(this.error_at(at, TOO_EARLY)),
            _ => Err(this.error_at(at, "“and” goes between what is true or false")),
        };

        self.chain(Self::equality, |this| (this.take_word("and") || this.take("&&")).then_some("and"), join)
    }

    fn equality(&mut self) -> Found<Option<Expr>> {
        self.skip_space();
        let at = self.position;
        let Some(mut left) = self.relation()? else { return Ok(None) };

        while let Some(symbol) = self.one_symbol(&["==", "!=", "<>", "=~", "!~"]) {
            let is_opposite = symbol.starts_with('!') || symbol == "<>";

            let is_so = if symbol.ends_with('~') {
                self.skip_space();
                let pattern_at = self.position;
                let pattern = self.take_quoted('/')?.ok_or_else(|| self.error("a /pattern/ was expected"))?;

                match &left {
                    Expr::None => continue,
                    Expr::Text(text) => self.matches(text, pattern, pattern_at)?,
                    Expr::Later(..) => return Err(self.error_at(at, TOO_EARLY)),
                    _ => return Err(self.error_at(at, "only text goes with a pattern")),
                }
            } else {
                let right = self.relation()?.ok_or_else(|| self.error("a value was expected"))?;

                if left == Expr::None {
                    continue;
                }

                self.compare(&left, "==", &right, at)?
            };

            left = Expr::Bool(is_so != is_opposite);
        }

        Ok(Some(left))
    }

    /// Whether the whole text is as the pattern says.
    fn matches(&self, text: &str, pattern: &str, at: usize) -> Found<bool> {
        let regex = Regex::new(&format!("\\A(?s:{pattern})\\z"));

        Ok(regex.map_err(|error| self.error_at(at, error.to_string()))?.is_match(text))
    }

    /// The text with something else wherever the pattern is found.
    fn replaced(&self, text: &str, pattern: &str, replacement: &Expr, at: usize) -> Found<Expr> {
        let regex = Regex::new(pattern).map_err(|error| self.error_at(at, error.to_string()))?;
        let by = replacement.to_text();
        let replaced = regex.replace_all(text, |found: &Captures| expanded(&by, found, text)).into_owned();

        Ok(match replacement {
            Expr::Later(..) if replaced.contains(&by) => Expr::Later(replaced, Extent::Part),
            _ => Expr::Text(replaced),
        })
    }

    fn compare(&self, left: &Expr, symbol: &str, right: &Expr, at: usize) -> Found<bool> {
        use std::cmp::Ordering::{Equal, Greater, Less};

        let order = match (left, right) {
            (Expr::Later(..), _) | (_, Expr::Later(..)) => return Err(self.error_at(at, TOO_EARLY)),
            (Expr::Int(left), Expr::Int(right)) => Some(left.cmp(right)),
            (Expr::Bool(left), Expr::Bool(right)) if symbol == "==" => Some(left.cmp(right)),
            (Expr::Text(_), _) | (_, Expr::Text(_)) => Some(left.to_text().cmp(&right.to_text())),
            _ => match (left.number(), right.number()) {
                (Some(left), Some(right)) if symbol == "==" => {
                    Some(if (left - right).abs() < 1e-8 { Equal } else { Less })
                }
                (Some(left), Some(right)) => left.partial_cmp(&right),
                _ => return Err(self.error_at(at, "these two cannot be compared")),
            },
        };

        Ok(match symbol {
            "==" => order == Some(Equal),
            "<" => order == Some(Less),
            ">" => order == Some(Greater),
            "<=" => order != Some(Greater),
            _ => order != Some(Less),
        })
    }

    fn relation(&mut self) -> Found<Option<Expr>> {
        self.chain(
            Self::sum,
            |this| this.one_symbol(&["<=", ">=", "<", ">"]),
            |this, left, symbol, right, at| Ok(Expr::Bool(this.compare(&left, symbol, &right, at)?)),
        )
    }

    fn sum(&mut self) -> Found<Option<Expr>> {
        self.chain(
            Self::product,
            |this| this.one_symbol(&["+", "-"]),
            |this, left, symbol, right, at| match (&left, &right) {
                (Expr::Text(_) | Expr::Later(..), _) | (_, Expr::Text(_) | Expr::Later(..)) if symbol == "+" => {
                    this.join(&left, &right, at)
                }
                _ => this.calculate(&left, symbol, &right, at),
            },
        )
    }

    /// One text after the other. What is known later may be meant as a number, and then only goes with real text.
    fn join(&self, left: &Expr, right: &Expr, at: usize) -> Found<Expr> {
        let is_number = |value: &Expr| !matches!(value, Expr::Text(_) | Expr::Later(_, Extent::Part));
        let is_unknown = |value: &Expr| matches!(value, Expr::Later(_, Extent::All));
        let joined = left.to_text() + &right.to_text();

        match (left, right) {
            _ if is_number(left) && is_number(right) && (is_unknown(left) || is_unknown(right)) => {
                Err(self.error_at(at, TOO_EARLY))
            }
            (Expr::Later(..), _) | (_, Expr::Later(..)) => Ok(Expr::Later(joined, Extent::Part)),
            _ => Ok(Expr::Text(joined)),
        }
    }

    fn product(&mut self) -> Found<Option<Expr>> {
        self.chain(
            Self::unary,
            |this| this.one_symbol(&["*", "/", "%"]),
            |this, left, symbol, right, at| this.calculate(&left, symbol, &right, at),
        )
    }

    fn calculate(&self, left: &Expr, symbol: &str, right: &Expr, at: usize) -> Found<Expr> {
        if matches!((left, right), (Expr::Later(..), _) | (_, Expr::Later(..))) {
            return Err(self.error_at(at, TOO_EARLY));
        }

        let numbers = left.number().zip(right.number());
        let (a, b) = numbers.ok_or_else(|| self.error_at(at, format!("“{symbol}” goes between numbers")))?;

        if b == 0.0 && matches!(symbol, "/" | "%") {
            return Err(self.error_at(at, "nothing can be divided by zero"));
        }

        if let (Expr::Int(a), Expr::Int(b)) = (left, right) {
            return Ok(Expr::Int(match symbol {
                "+" => a.wrapping_add(*b),
                "-" => a.wrapping_sub(*b),
                "*" => a.wrapping_mul(*b),
                "/" => a.wrapping_div(*b),
                _ => a.wrapping_rem(*b),
            }));
        }

        Ok(Expr::Number(match symbol {
            "+" => a + b,
            "-" => a - b,
            "*" => a * b,
            "/" => a / b,
            _ => a % b,
        }))
    }

    fn unary(&mut self) -> Found<Option<Expr>> {
        self.skip_space();
        let at = self.position;

        if let Some(reference) = self.reference()? {
            return self.value_of(&reference).map(Some);
        }

        if self.take("(") {
            let value = self.required_expression()?;
            self.expect(")")?;

            return Ok(Some(value));
        }

        if let Some(sign) = self.one_symbol(&["-", "+", "!"]).or_else(|| self.take_word("not").then_some("!")) {
            let value = self.deeper(|this| this.unary())?.ok_or_else(|| self.error("a value was expected"))?;

            return Ok(Some(match (sign, value) {
                (_, Expr::None) => Expr::None,
                ("+", value) => value,
                ("-", Expr::Int(value)) => Expr::Int(value.wrapping_neg()),
                ("-", Expr::Number(value)) => Expr::Number(-value),
                ("!", Expr::Bool(value)) => Expr::Bool(!value),
                ("-" | "!", Expr::Later(..)) => return Err(self.error_at(at, TOO_EARLY)),
                ("-", _) => return Err(self.error_at(at, "only numbers can be below zero")),
                _ => return Err(self.error_at(at, "“not” goes before what is true or false")),
            }));
        }

        let word = self.peek_word();

        if !word.is_empty() {
            self.position += word.len();
            let value = self.function(word, at)?;

            if value.is_none() {
                self.position = at;
            }

            return Ok(value);
        }

        let start = self.position;

        if let Some(text) = self.take_quoted('"')? {
            return self.unquoted(text, start).map(Some);
        }

        self.literal()
    }

    fn literal(&mut self) -> Found<Option<Expr>> {
        let digits = self.rest().bytes().take_while(u8::is_ascii_digit).count();
        let Some((number, rest)) = leading_number(self.rest()) else { return Ok(None) };
        let length = self.rest().len() - rest.len();

        let value = if length > digits {
            Expr::Number(number)
        } else {
            let whole = self.rest()[..digits].parse().map_err(|_| self.error("this number is too large"))?;

            Expr::Int(whole)
        };

        self.position += length;

        Ok(Some(if self.is_skipping() { Expr::None } else { value }))
    }

    fn unquoted(&self, text: &str, at: usize) -> Found<Expr> {
        if self.is_skipping() {
            return Ok(Expr::None);
        }

        let mut plain = String::with_capacity(text.len());
        let mut letters = text.chars();

        while let Some(letter) = letters.next() {
            plain.push(match letter {
                '\\' => match letters.next() {
                    Some('r') => '\r',
                    Some('n') => '\n',
                    Some(letter @ ('"' | '\\')) => letter,
                    _ => return Err(self.error_at(at, "after \\ there has to be r, n, \" or \\")),
                },
                letter => letter,
            });
        }

        Ok(Expr::Text(plain))
    }

    /// `None` for a word that is no function, but belongs to a condition.
    fn function(&mut self, name: &str, at: usize) -> Found<Option<Expr>> {
        let value = match name {
            "true" | "false" if self.is_skipping() => return Ok(Some(Expr::None)),
            "true" | "false" => return Ok(Some(Expr::Bool(name == "true"))),
            "min" | "max" | "random" | "digits" | "zdigits" | "int" | "round" | "ceil" | "floor"
            | "filament_change" => {
                self.expect("(")?;
                let mut values = vec![self.required_expression()?];

                while self.take(",") {
                    values.push(self.required_expression()?);
                }

                self.expect(")")?;

                let counts = match name {
                    "min" | "max" | "random" => 2..=2,
                    "digits" | "zdigits" => 2..=3,
                    _ => 1..=1,
                };

                if !counts.contains(&values.len()) {
                    return Err(self.error_at(at, format!("{name}() takes another number of values")));
                }

                if self.is_skipping() { Expr::None } else { self.calculated(name, &values, at)? }
            }
            "is_nil" | "empty" | "size" => {
                self.expect("(")?;
                let reference = self.required_reference()?;
                self.expect(")")?;

                self.asked(name, &reference)?
            }
            "one_of" => {
                self.expect("(")?;
                let value = self.one_of()?;
                self.expect(")")?;

                value
            }
            "regex_replace" => {
                self.expect("(")?;
                let subject = self.required_expression()?;
                self.expect(",")?;
                self.skip_space();
                let pattern_at = self.position;
                let pattern = self.take_quoted('/')?.ok_or_else(|| self.error("a /pattern/ was expected"))?;
                self.expect(",")?;
                let replacement = self.required_expression()?;
                self.expect(")")?;

                match subject {
                    Expr::None => Expr::None,
                    Expr::Text(text) => self.replaced(&text, pattern, &replacement, pattern_at)?,
                    Expr::Later(..) => return Err(self.error_at(at, TOO_EARLY)),
                    _ => return Err(self.error_at(at, "only text goes with a pattern")),
                }
            }
            "interpolate_table" => {
                self.expect("(")?;
                let value = self.interpolated()?;
                self.expect(")")?;

                value
            }
            _ => return Ok(None),
        };

        Ok(Some(value))
    }

    fn calculated(&mut self, name: &str, values: &[Expr], at: usize) -> Found<Expr> {
        if values.iter().any(|value| matches!(value, Expr::Later(..))) {
            return Err(self.error_at(at, TOO_EARLY));
        }

        let wrong = self.error_at(at, format!("{name}() takes numbers"));
        let first = values[0].number().ok_or_else(|| wrong.clone())?;

        // Those of one number.
        let whole = match name {
            "filament_change" => {
                self.filament = values[0].integer().ok_or(wrong)?.max(0) as usize;

                return Ok(Expr::None);
            }
            "int" => Some(first),
            "round" => Some(first.round()),
            "ceil" => Some(first.ceil()),
            "floor" => Some(first.floor()),
            _ => None,
        };

        if let Some(whole) = whole {
            return Ok(Expr::Int(whole as i32));
        }

        if name.ends_with("digits") {
            let count =
                |value: &Expr| if let Expr::Int(count) = value { Some((*count).clamp(0, 64) as usize) } else { None };

            let width = count(&values[1]).ok_or_else(|| wrong.clone())?;

            let (number, decimals) = match values.get(2) {
                Some(decimals) => (first, count(decimals).ok_or(wrong)?),
                None => (first.round(), 0),
            };

            return Ok(Expr::Text(if name == "zdigits" {
                format!("{number:0width$.decimals$}")
            } else {
                format!("{number:width$.decimals$}")
            }));
        }

        let second = values[1].number().ok_or(wrong)?;
        let is_whole = matches!(values, [Expr::Int(_), Expr::Int(_)]);

        let value = match name {
            "min" => first.min(second),
            "max" => first.max(second),
            _ if second < first => return Err(self.error_at(at, "the first number must be the smaller one")),
            _ => {
                let Some(memory) = &mut self.memory else { return Err(self.error_at(at, "chance has no place here")) };
                let share = memory.random();

                if is_whole {
                    first + (share * (second - first + 1.0)).floor()
                } else {
                    first + share * (second - first)
                }
            }
        };

        Ok(if is_whole { Expr::Int(value as i32) } else { Expr::Number(value) })
    }

    /// Of a variable, not of its value.
    fn asked(&self, name: &str, reference: &Reference) -> Found<Expr> {
        let Some(view) = self.view(reference) else { return Ok(Expr::None) };
        let error = |problem: &str| Err(self.error_at(reference.at, problem));

        if name == "is_nil" {
            let index = match reference.index {
                None if view.is_list => return error("this is a list, and which value is not said"),
                index => index.unwrap_or(0),
            };

            return match view.items.get(index).or(view.items.first()) {
                Some(item) => Ok(Expr::Bool(*item == Item::Nil)),
                None => error("this list is empty"),
            };
        }

        if !view.is_list || reference.index.is_some() {
            return error("this is no list");
        }

        Ok(if name == "empty" { Expr::Bool(view.items.is_empty()) } else { Expr::Int(view.items.len() as i32) })
    }

    fn one_of(&mut self) -> Found<Expr> {
        self.skip_space();
        let at = self.position;
        let text = self.unary()?.ok_or_else(|| self.error("a value was expected"))?;
        let mut is_any = false;

        if self.take(",") {
            loop {
                self.skip_space();
                let pattern_at = self.position;
                let is_pattern = self.take("~");

                let (pattern, is_pattern) = if !is_pattern && let Some(pattern) = self.take_quoted('/')? {
                    (Expr::Text(pattern.to_owned()), true)
                } else if let Some(pattern) = self.unary()? {
                    (pattern, is_pattern)
                } else if is_pattern {
                    return Err(self.error("a pattern was expected"));
                } else {
                    break;
                };

                self.take(",");

                match (&text, &pattern) {
                    _ if is_any || self.is_skipping() => (),
                    (Expr::Text(text), Expr::Text(pattern)) if is_pattern => {
                        is_any = self.matches(text, pattern, pattern_at)?;
                    }
                    (Expr::Text(text), Expr::Text(other)) => is_any = text == other,
                    (Expr::Later(..), _) | (_, Expr::Later(..)) => return Err(self.error_at(at, TOO_EARLY)),
                    _ => return Err(self.error_at(at, "one_of() takes text")),
                }
            }
        }

        Ok(if self.is_skipping() { Expr::None } else { Expr::Bool(is_any) })
    }

    /// Between the points of a table.
    fn interpolated(&mut self) -> Found<Expr> {
        self.skip_space();
        let at = self.position;
        let value = self.unary()?.ok_or_else(|| self.error("a number was expected"))?;
        self.expect(",")?;
        let mut table = Vec::new();

        while self.take("(") {
            let x = self.unary()?.ok_or_else(|| self.error("a number was expected"))?;
            self.expect(",")?;
            let y = self.unary()?.ok_or_else(|| self.error("a number was expected"))?;
            self.expect(")")?;
            self.take(",");

            if !self.is_skipping() {
                let point = x.number().zip(y.number());
                table.push(point.ok_or_else(|| self.error_at(at, "a table is made of numbers"))?);
            }
        }

        if self.is_skipping() {
            return Ok(Expr::None);
        }

        let x = value.number().ok_or_else(|| self.error_at(at, "only a number can be looked up in a table"))?;

        if table.windows(2).any(|pair| pair[0].0 > pair[1].0) {
            return Err(self.error_at(at, "a table has to go up"));
        }

        for pair in table.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);

            if (x0..=x1).contains(&x) {
                return Ok(Expr::Number(if x == x0 {
                    y0
                } else if x == x1 {
                    y1
                } else if (x0 - x1).abs() < EPSILON {
                    0.5 * (y0 + y1)
                } else {
                    let share = (x - x0) / (x1 - x0);

                    (1.0 - share) * y0 + share * y1
                }));
            }
        }

        match (table.first(), table.last()) {
            (Some((first, y)), _) if x < *first && x > first - EPSILON => Ok(Expr::Number(*y)),
            (_, Some((last, y))) if x > *last && x < last + EPSILON => Ok(Expr::Number(*y)),
            _ => Err(self.error_at(at, "this is outside of the table")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(own: &[(&str, &str)]) -> Settings {
        let mut settings = Settings::default();

        for definition in crate::definitions() {
            settings.put(definition, definition.usual.clone());
        }

        for (key, text) in own {
            settings.set(key, text).unwrap();
        }

        settings
    }

    /// Those of OrcaSlicer's own test.
    fn placeholders() -> Placeholders {
        let mut placeholders = Placeholders::new(settings(&[
            ("printer_notes", "  PRINTER_VENDOR_PRUSA3D  PRINTER_MODEL_MK2  "),
            ("nozzle_diameter", "0.6,0.6,0.6,0.6"),
            ("nozzle_temperature", "357,359,363,378"),
            ("inner_wall_line_width", "150%"),
            ("scarf_joint_speed", "50%"),
            ("filament_notes", "testnotes"),
            ("enable_pressure_advance", "1"),
        ]));

        placeholders.set("foo", 0);
        placeholders.set("bar", 2);
        placeholders.set("num_extruders", 4);

        placeholders
    }

    fn try_to_fill(placeholders: &Placeholders, template: &str) -> Found<String> {
        placeholders.fill(template, 0, &BTreeMap::new(), &mut Memory::default())
    }

    fn check(cases: &[(&str, &str)]) {
        for (template, expected) in cases {
            assert_eq!(try_to_fill(&placeholders(), template).as_deref(), Ok(*expected), "{template}");
        }
    }

    #[test]
    fn settings_are_filled_in() {
        check(&[
            ("[nozzle_temperature[foo]]", "357"),
            ("{nozzle_temperature[foo]}", "357"),
            ("{nozzle_temperature[bar]}", "363"),
            ("[nozzle_temperature_1]", "359"),
            ("test [ nozzle_temperature [foo] ] \n hu", "test 357 \n hu"),
            ("{}nothing", "nothing"),
            (" \n G28 \n", "G28 \n"),
        ]);
    }

    #[test]
    fn numbers_are_calculated() {
        check(&[
            ("{2*3}", "6"),
            ("{2*3/6}", "1"),
            ("{2*3/12}", "0"),
            ("{2.*3/12}", "0.5"),
            ("{10%2.5}", "0"),
            ("{11%2.5}", "1"),
            ("{2*(3-12)}", "-18"),
            ("{2*foo*(3-12)}", "0"),
            ("{2*bar*(3-12)}", "-36"),
            ("{2.5*bar*(3-12)}", "-45"),
            ("{min(12, 14)}", "12"),
            ("{max(12, 14)}", "14"),
            ("{min(13.4, -1238.1)}", "-1238.1"),
            ("{max(13.4, -1238.1)}", "13.4"),
            ("{int(13.4)}", "13"),
            ("{int(-13.4)}", "-13"),
            ("{round(13.4)}", "13"),
            ("{round(-13.4)}", "-13"),
            ("{round(13.6)}", "14"),
            ("{round(-13.6)}", "-14"),
            ("{digits(5, 15)}", "              5"),
            ("{digits(5., 15)}", "              5"),
            ("{zdigits(5, 15)}", "000000000000005"),
            ("{zdigits(5., 15)}", "000000000000005"),
            ("{digits(5, 15, 8)}", "     5.00000000"),
            ("{zdigits(5, 15, 8)}", "000005.00000000"),
            ("{digits(13.84375892476, 15, 8)}", "    13.84375892"),
            ("{zdigits(13.84375892476, 15, 8)}", "000013.84375892"),
            ("{interpolate_table(13.84375892476, (0, 0), (20, 20))}", "13.8438"),
            ("{interpolate_table(13, (0, 0), (20, 20), (30, 20))}", "13"),
            ("{interpolate_table(25, (0, 0), (20, 20), (30, 20))}", "20"),
        ]);
    }

    #[test]
    fn percentages_are_of_another_setting() {
        check(&[
            ("{line_width}", "0.675"),
            ("{min_width_top_surface}", "2.7"),
            ("{small_perimeter_speed}", "30"),
            ("{infill_anchor}", "2.7"),
            // What is no list has the same value at any place.
            ("{small_perimeter_speed[bar]}", "30"),
            ("{retraction_length[99]}", "0.8"),
        ]);

        assert!(try_to_fill(&placeholders(), "{scarf_joint_speed}").is_err());
    }

    #[test]
    fn conditions_hold_or_do_not() {
        for (condition, expected) in [
            ("12 == 12", true),
            ("12 != 12", false),
            (r#""has some PATTERN embedded" =~ /.*PATTERN.*/"#, true),
            (r#""has some PATTERN embedded" =~ /.*PTRN.*/"#, false),
            ("foo + 2 == bar", true),
            ("foo + 3 == bar", false),
            ("(12 == 12) and (13 != 14)", true),
            ("(12 == 12) && (13 != 14)", true),
            ("(12 == 12) or (13 == 14)", true),
            ("(12 == 12) || (13 == 14)", true),
            ("(12 == 12) and not (13 == 14)", true),
            ("(12 == 12) ? (1 - 1 == 0) : (2 * 2 == 3)", true),
            ("(12 == 21/2) ? (1 - 1 == 0) : (2 * 2 == 3)", false),
            ("(12 == 13) ? (1 - 1 == 3) : (2 * 2 == 4)", true),
            ("(12 == 2 * 6) ? (1 - 1 == 3) : (2 * 2 == 4)", false),
            ("12 < 3", false),
            ("12 < 22", true),
            ("12 > 3", true),
            ("12 > 22", false),
            ("12 <= 3", false),
            ("12 <= 22", true),
            ("12 >= 3", true),
            ("12 >= 22", false),
            ("12 <= 12", true),
            ("12 >= 12", true),
            (
                "printer_notes=~/.*PRINTER_VENDOR_PRUSA3D.*/ and printer_notes=~/.*PRINTER_MODEL_MK2.*/ and \
                 nozzle_diameter[0]==0.6 and num_extruders>1",
                true,
            ),
            ("printer_notes=~/.*PRUSA2D.*/ or (nozzle_diameter[0]==0.6 and num_extruders>1)", true),
            ("printer_notes=~/.*PRUSA2D.*/ or (nozzle_diameter[0]==0.3 and num_extruders>1)", false),
        ] {
            assert_eq!(placeholders().is_true(condition), Ok(expected), "{condition}");
        }
    }

    #[test]
    fn variables_can_be_made_and_changed() {
        for scope in ["local", "global"] {
            for (template, expected) in [
                ("{local myint = 33+2}{myint}", "35"),
                (r#"{local mystr = "mine" + "only" + "mine"}{mystr}"#, "mineonlymine"),
                ("{local mybool = 1 + 1 == 2}{mybool}", "true"),
                ("{local myint = 33+2}{myint = 12}{myint}", "12"),
                (r#"{local mystr = "mine"}{mystr = "yours"}{mystr}"#, "yours"),
                ("{local mybool = 1 + 1 == 2}{mybool = false}{mybool}", "false"),
                ("{local myint = 33+2}{local myint = 12}{myint}", "12"),
                (r#"{local mystr = "mine"}{local mystr = "yours"}{mystr}"#, "yours"),
                ("{local myint = repeat(2*3, 4*6)}{myint[5]}", "24"),
                (r#"{local mystr = repeat(2*3, "mine" + "only")}{mystr[5]}"#, "mineonly"),
                ("{local mybool = repeat(5, 1 + 1 == 2)}{mybool[4]}", "true"),
                ("{local myint = (2*3, 4*6, 5*5)}{myint[1]}", "24"),
                (r#"{local mystr = (2*3, "mine" + "only", 8)}{mystr[1]}{mystr[0]}"#, "mineonly6"),
                ("{local mybool = (3*3 == 8, 1 + 1 == 2)}{mybool[1]}", "true"),
                ("{local myint = nozzle_temperature}{myint[0]}", "357"),
                ("{local mystr = filament_notes}{mystr[0]}", "testnotes"),
                ("{local mybool = enable_pressure_advance}{mybool[0]}", "true"),
                ("{local myint = nozzle_temperature}{myint = repeat(2*3, 4*6)}{myint[5]}", "24"),
                ("{local myint = nozzle_temperature}{myint = (2*3, 4*6)}{myint[1]}", "24"),
                ("{local myint = nozzle_temperature}{myint = (1)}{myint = nozzle_temperature}{myint[0]}", "357"),
                ("{local myint = (0, 1, 2, 3)}{size(myint)}", "4"),
                ("{local myint = (0);myint=();size(myint)}", "0"),
                ("{local myint = (0, 1, 2, 3)}{empty(myint)}", "false"),
                ("{local myint = (0);myint=();empty(myint)}", "true"),
            ] {
                check(&[(&template.replace("local", scope), expected)]);
            }
        }
    }

    #[test]
    fn only_the_branch_that_is_taken_counts() {
        let floats = "local myfloats = (1., 2., 3., 4., 5., 6., 7.)";
        let ints = "local myints = (6, 5, 4, 3, 2, 1)";

        for (template, expected) in [
            ("{if 1 == 1}{INTS}{else}{FLOATS}{endif}{myints[1]},{size(myints)}", "5,6"),
            ("{if 1 == 0}{INTS}{else}{FLOATS}{endif}{size(myfloats)}", "7"),
            ("{if 1 == 0 then INTS;else;FLOATS;endif}{size(myfloats)}", "7"),
            (
                "{if 1 == 1}{if 2 == 3}{nejaka / haluz}{else}{INTS}{endif}{else}{if zase * haluz}{else}{FLOATS}\
                 {endif}{endif}{size(myints)}",
                "6",
            ),
            ("{if false then else;FLOATS;endif}{size(myfloats)}", "7"),
            (
                "{if 1 == 1 then if 2 == 3}nejaka / haluz{else INTS endif else if zase * haluz then else FLOATS \
                 endif endif}{size(myints)}",
                "6",
            ),
            (
                "{if 1 == 1 then if 2 == 3 then nejaka / haluz else}{INTS}{endif else if zase * haluz then else \
                 FLOATS endif endif}{size(myints)}",
                "6",
            ),
            (
                "{if 1 == 1 then if 2 == 3 then nejaka / haluz else}{INTS}{endif else}{if zase * haluz}{else FLOATS \
                 endif}{endif}{size(myints)}",
                "6",
            ),
            ("{if false then elsif false then else endif}", ""),
            ("{if false}{local a = layer_height + 1}{endif}ok", "ok"),
            ("{if false}{no_such_var}[no_such_var]{endif}ok", "ok"),
            ("{if foo == 1}one{elsif foo == 0}zero{elsif foo == 0}again{else}more{endif}", "zero"),
        ] {
            check(&[(&template.replace("INTS", ints).replace("FLOATS", floats), expected)]);
        }
    }

    #[test]
    fn mistakes_say_where_they_are() {
        for (template, line, column) in [
            ("G28\nM104 S{nozle}", 2, 8),
            ("{if foo == 0}yes", 1, 17),
            ("no{endif}", 1, 3),
            ("{1/0}", 1, 2),
            ("{foo = 1}", 1, 2),
            ("{nozzle_temperature}", 1, 2),
            ("{\"open}", 1, 2),
            ("[nothing]", 1, 2),
        ] {
            let error = try_to_fill(&placeholders(), template).unwrap_err();

            assert_eq!((error.line, error.column), (line, column), "{template}: {error}");
        }

        let deep = format!("{{{}1{}}}", "(".repeat(100_000), ")".repeat(100_000));

        assert!(try_to_fill(&placeholders(), &deep).is_err());
        assert!(try_to_fill(&placeholders(), &format!("{{{}1}}", "-".repeat(100_000))).is_err());
    }

    #[test]
    fn what_is_put_out_and_what_is_global_stays() {
        let mut memory = Memory::default();
        memory.outputs.insert("position".to_owned(), (&[1.0, 2.0, 3.0][..]).into());
        let mut fill = |template| placeholders().fill(template, 0, &BTreeMap::new(), &mut memory);

        assert_eq!(fill("{global count = 1}{position[2] = 7}").as_deref(), Ok(""));
        assert_eq!(fill("{count + position[2]}").as_deref(), Ok("8"));
        assert_eq!(memory.outputs["position"].number(2), Some(7.0));
    }

    /// The rest of OrcaSlicer's own cases with variables.
    #[test]
    fn variables_can_have_every_kind_of_value() {
        check(&[
            (r#"{global myint = 33+2}{myint}"#, "35"),
            (r#"{global mystr = "mine" + "only" + "mine"}{mystr}"#, "mineonlymine"),
            (r#"{global mybool = 1 + 1 == 2}{mybool}"#, "true"),
            (r#"{local mystr = "mine" + "only" + "mine"}{mystr = "yours"}{mystr}"#, "yours"),
            (r#"{global myint = 33+2}{myint = 12}{myint}"#, "12"),
            (r#"{global mystr = "mine" + "only" + "mine"}{mystr = "yours"}{mystr}"#, "yours"),
            (r#"{global mybool = 1 + 1 == 2}{mybool = false}{mybool}"#, "false"),
            (r#"{local mystr = "mine" + "only" + "mine"}{local mystr = "yours"}{mystr}"#, "yours"),
            (r#"{local mybool = 1 + 1 == 2}{local mybool = false}{mybool}"#, "false"),
            (r#"{global myint = 33+2}{global myint = 12}{myint}"#, "12"),
            (r#"{global mystr = "mine" + "only" + "mine"}{global mystr = "yours"}{mystr}"#, "yours"),
            (r#"{global mybool = 1 + 1 == 2}{global mybool = false}{mybool}"#, "false"),
            (r#"{local mystr = repeat(2*3, "mine" + "only" + "mine")}{mystr[5]}"#, "mineonlymine"),
            (r#"{global myint = repeat(2*3, 4*6)}{myint[5]}"#, "24"),
            (r#"{global mystr = repeat(2*3, "mine" + "only" + "mine")}{mystr[5]}"#, "mineonlymine"),
            (r#"{global mybool = repeat(5, 1 + 1 == 2)}{mybool[4]}"#, "true"),
            (r#"{local mystr = (2*3, "mine" + "only" + "mine", 8)}{mystr[1]}"#, "mineonlymine"),
            (r#"{global myint = (2*3, 4*6, 5*5)}{myint[1]}"#, "24"),
            (r#"{global mystr = (2*3, "mine" + "only" + "mine", 8)}{mystr[1]}"#, "mineonlymine"),
            (r#"{global mybool = (2*3 == 8, 1 + 1 == 2, 5*5 != 33)}{mybool[1]}"#, "true"),
            (r#"{global myint = nozzle_temperature}{myint[0]}"#, "357"),
            (r#"{global mystr = filament_notes}{mystr[0]}"#, "testnotes"),
            (r#"{global mybool = enable_pressure_advance}{mybool[0]}"#, "true"),
            (
                r#"{local mystr = filament_notes}{mystr = repeat(2*3, "mine" + "only" + "mine")}{mystr[5]}"#,
                "mineonlymine",
            ),
            (r#"{local mystr = filament_notes}{mystr = (2*3, "mine" + "only" + "mine")}{mystr[1]}"#, "mineonlymine"),
            (
                r#"{local mystr = filament_notes}{mystr = (2*3, "mine" + "only" + "mine")}{mystr = filament_notes}{mystr[0]}"#,
                "testnotes",
            ),
            (r#"{local mybool = enable_pressure_advance}{mybool = repeat(2*3, true)}{mybool[5]}"#, "true"),
            (r#"{local mybool = enable_pressure_advance}{mybool = (false, true)}{mybool[1]}"#, "true"),
            (
                r#"{local mybool = enable_pressure_advance}{mybool = (false, false)}{mybool = enable_pressure_advance}{mybool[0]}"#,
                "true",
            ),
        ]);
    }

    #[test]
    fn lists_have_a_value_for_each_extruder() {
        let placeholders = Placeholders::new(settings(&[("pressure_advance", "1.5,2.0,3.0,4.0")]));

        // One that is not there is the first.
        for (template, expected) in
            [("{pressure_advance}", "1.5"), ("{pressure_advance[2]}", "3"), ("{pressure_advance[99]}", "1.5")]
        {
            assert_eq!(try_to_fill(&placeholders, template).as_deref(), Ok(expected), "{template}");
        }
    }

    #[test]
    fn percentages_are_of_the_value_for_the_same_extruder() {
        let mut placeholders = Placeholders::new(settings(&[
            ("outer_wall_speed", "60,70,80,90"),
            ("small_perimeter_speed", "50%,80%,0,50%"),
        ]));

        placeholders.set("foo", 0);
        placeholders.set("bar", 1);
        placeholders.set("baz", 3);

        for (template, expected) in [
            ("{small_perimeter_speed[0]}", "30"),
            ("{small_perimeter_speed[1]}", "56"),
            ("{small_perimeter_speed[2]}", "0"),
            ("{small_perimeter_speed[3]}", "45"),
            ("{small_perimeter_speed[foo]}", "30"),
            ("{small_perimeter_speed[bar]}", "56"),
            ("{small_perimeter_speed[baz]}", "45"),
            ("{small_perimeter_speed[99]}", "30"),
            ("{small_perimeter_speed}", "30"),
            ("{outer_wall_speed}", "60"),
            ("{outer_wall_speed[2]}", "80"),
        ] {
            assert_eq!(try_to_fill(&placeholders, template).as_deref(), Ok(expected), "{template}");
        }
    }

    #[test]
    fn a_list_without_a_number_is_about_the_filament_or_its_nozzle() {
        let fill = |map: &str, template: &str, filament: usize| {
            let settings = settings(&[("z_hop", "0.4,3"), ("nozzle_diameter", "0.4,0.6"), ("filament_map", map)]);

            Placeholders::new(settings).fill(template, filament, &BTreeMap::new(), &mut Memory::default()).unwrap()
        };

        for (map, template, expected) in [
            ("1,1", "{z_hop}", ["0.4", "3"]),
            ("1,1", "{nozzle_diameter}", ["0.4", "0.4"]),
            ("1,2", "{nozzle_diameter}", ["0.4", "0.6"]),
        ] {
            assert_eq!([0, 1].map(|filament| fill(map, template, filament)), expected, "{template} with {map}");
        }
    }

    #[test]
    fn text_is_replaced() {
        check(&[
            (r#"{regex_replace("part.stl", /\.[^.]*$/, "")}"#, "part"),
            (r#"{regex_replace("Bracket v2.1", /\.stl$/, "")}"#, "Bracket v2.1"),
            (r#"{regex_replace("a-b-c", /-/, "_")}"#, "a_b_c"),
            (r#"{regex_replace("v12", /v(\d+)/, "$1")}"#, "12"),
            (r#"{regex_replace("v12", /\d/, "<$&$$>")}"#, "v<1$><2$>"),
            (r#"{regex_replace("part.stl", /\.[^.]*$/, "") + ".gcode"}"#, "part.gcode"),
            (r#"{if false}{regex_replace("x", /x/, "y")}{endif}done"#, "done"),
            (r#"{local n = "part.stl"}{regex_replace(n, /\.[^.]*$/, "")}"#, "part"),
        ]);

        for template in [r#"{regex_replace("x", /[/, "")}"#, r#"{regex_replace(123, /2/, "")}"#] {
            assert!(try_to_fill(&placeholders(), template).is_err(), "{template}");
        }
    }

    /// Weights and times, which are there once the print is.
    fn with_later() -> Placeholders {
        let mut placeholders = placeholders();
        placeholders.set("total_weight", Variable::known_later("@WEIGHT@"));
        placeholders.set("used_filament", Variable::known_later("@LENGTH@"));
        placeholders.set("label", "W");

        placeholders
    }

    #[test]
    fn what_is_known_later_can_be_written() {
        for (template, expected) in [
            ("{total_weight}", "@WEIGHT@"),
            ("[total_weight]", "@WEIGHT@"),
            (r#"{label + ": " + total_weight + "g"}"#, "W: @WEIGHT@g"),
            (r#"{total_weight + "g, " + used_filament + "m"}"#, "@WEIGHT@g, @LENGTH@m"),
            (r#"{"W " + total_weight + "g for " + 3 + " parts"}"#, "W @WEIGHT@g for 3 parts"),
            ("{true ? total_weight : 0}", "@WEIGHT@"),
            (r#"{regex_replace("x", /x/, total_weight)}"#, "@WEIGHT@"),
            ("{local w = total_weight}{w}", "@WEIGHT@"),
            ("{if false}{total_weight * 2}{endif}ok", "ok"),
            ("{label + 1}", "W1"),
            (r#"{if label > "A"}yes{endif}"#, "yes"),
            (r#"{if regex_replace(label, /X/, total_weight) == "W"}yes{endif}"#, "yes"),
        ] {
            assert_eq!(try_to_fill(&with_later(), template).as_deref(), Ok(expected), "{template}");
        }
    }

    #[test]
    fn what_is_known_later_cannot_be_used() {
        for template in [
            "{total_weight + 1}",
            "{1 + total_weight}",
            "{total_weight * 2}",
            "{-total_weight}",
            "{int(total_weight)}",
            "{min(total_weight, 5)}",
            "{digits(total_weight, 5)}",
            "{total_weight + used_filament}",
            "{if total_weight > 100}heavy{endif}",
            r#"{if total_weight == "1"}one{endif}"#,
            "{total_weight and true}",
            "{total_weight ? 1 : 0}",
            "{if total_weight =~ /1.*/}one{endif}",
            r#"{one_of(total_weight, "1")}"#,
            r#"{regex_replace(total_weight, /1/, "2")}"#,
            r#"{("W" + total_weight) == "W1"}"#,
            "{filament_change(total_weight)}",
            r#"{regex_replace("x", /x/, total_weight) * 2}"#,
            r#"{if regex_replace("x", /x/, "W" + total_weight) > "W1"}heavy{endif}"#,
            "{local w = total_weight}{w > 1}",
            r#"{global g = "W" + total_weight}{if g == "W1"}one{endif}"#,
        ] {
            let error = try_to_fill(&with_later(), template).unwrap_err();

            assert!(error.to_string().contains(TOO_EARLY), "{template}: {error}");
        }

        // Another mistake is still that.
        let error = try_to_fill(&with_later(), r#"{global v = (1, 2)}{global v = "W" + total_weight}"#).unwrap_err();

        assert!(!error.to_string().contains(TOO_EARLY), "{error}");
    }

    #[test]
    fn conditions_find_the_right_printers() {
        let is_true = |condition: &str| placeholders().is_true(condition).unwrap();

        assert!(is_true(
            "printer_notes=~/.*PRINTER_VENDOR_PRUSA3D.*/ and printer_notes=~/.*PRINTER_MODEL_MK2.*/ and \
             nozzle_diameter[0]==0.6 and num_extruders>1"
        ));

        let other = "printer_notes=~/.*PRINTER_VEwerfNDOR_PRUSA3D.*/ or printer_notes=~/.*PRINTertER_MODEL_MK2.*/ or ";

        assert!(is_true(&format!("{other}(nozzle_diameter[0]==0.6 and num_extruders>1)")));
        assert!(!is_true(&format!("{other}(nozzle_diameter[0]==0.3 and num_extruders>1)")));
    }
}
