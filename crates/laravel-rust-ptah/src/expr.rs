//! A linguagem das formulas `colsOnChange` (campos calculados): o mesmo subconjunto do
//! `symfony/expression-language` que o ptah PHP avalia em `applyFieldOnChange`, feito a mao,
//! sem `eval` e sem nada fora do que esta aqui.
//!
//! O que existe (a sintaxe do Symfony):
//!
//! - variaveis: `data` (os valores do formulario) e `value` (o do campo que mudou); outro nome
//!   e erro (`nome ?? x` vale `x`, como o `NullCoalescedNameNode`);
//! - literais: numeros (`12`, `1.5`, `1_000`, `1e3`, `.5`), textos com `'...'` ou `"..."`
//!   (escapes do `stripcslashes`), `true`, `false`, `null` (tambem em maiusculas), listas
//!   `[1, 2]` e mapas `{'total': 1, nome: 2, (1 + 1): 3}`;
//! - acesso: `data['qty']` (chave que falta e erro, como o aviso do PHP que o Laravel transforma
//!   em excecao; `data['x'] ?? 0` nao), `a?.b`; `a.b` e `a.b()` sao erro (dado nao e objeto);
//! - operadores, na precedencia do Symfony: `not`/`!` (unario), `-`/`+` (unarios), `**`
//!   (a direita), `* / %`, `~` (concatena), `+ -`, `..` (intervalo), `<< >>`, `== === != !== < >
//!   <= >= in not in contains starts with ends with matches`, `&`, `^`, `|`, `and`/`&&`, `xor`,
//!   `or`/`||`, `?:` (ternario, com `a ?: b` e `a ? b`) e `??`;
//! - funcoes: `merge(a, b, ...)` (array_merge), `now()` (`Y-m-d H:i:s`), `upper(s)`, `lower(s)`,
//!   `slug(s)` (Str::slug) e `uuid()`. Qualquer outra e erro.
//!
//! A aritmetica segue o PHP 8: texto numerico vira numero, `null` vira 0, texto que nao e numero
//! (inclusive o vazio) e erro; inteiro que estoura vira float; `/` exata entre inteiros da inteiro;
//! divisao por zero e erro. Um erro nunca derruba o formulario: a formula so nao muda nada.

use std::cmp::Ordering;

use serde_json::{Map, Value};

/// Um valor do PHP.
#[derive(Debug, Clone)]
pub enum V {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<(Key, V)>),
}

/// A chave de um array do PHP (`"12"` vira 12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Int(i64),
    Str(String),
}

impl Key {
    fn of(value: &V) -> Result<Self, String> {
        Ok(match value {
            V::Null => Key::Str(String::new()),
            V::Bool(b) => Key::Int(i64::from(*b)),
            V::Int(i) => Key::Int(*i),
            V::Float(f) => Key::Int(*f as i64),
            V::Str(s) => Key::from_text(s),
            V::Arr(_) => return Err("Illegal offset type".into()),
        })
    }

    fn from_text(s: &str) -> Self {
        // Um inteiro decimal canonico (sem zero a esquerda, sem +) vira chave inteira.
        let canonical = s == "0" || (!s.starts_with('0') && !s.starts_with("-0") && !s.starts_with('+'));
        match s.parse::<i64>() {
            Ok(i) if canonical && !s.is_empty() => Key::Int(i),
            _ => Key::Str(s.to_owned()),
        }
    }

    fn text(&self) -> String {
        match self {
            Key::Int(i) => i.to_string(),
            Key::Str(s) => s.clone(),
        }
    }
}

fn arr_set(items: &mut Vec<(Key, V)>, key: Key, value: V) {
    match items.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = value,
        None => items.push((key, value)),
    }
}

fn next_index(items: &[(Key, V)]) -> i64 {
    items.iter().filter_map(|(k, _)| if let Key::Int(i) = k { Some(*i + 1) } else { None }).max().unwrap_or(0).max(0)
}

impl V {
    /// Um valor JSON como o PHP o recebe (`json_decode(..., true)`).
    pub fn from_json(value: &Value) -> V {
        match value {
            Value::Null => V::Null,
            Value::Bool(b) => V::Bool(*b),
            Value::Number(n) => n.as_i64().map_or_else(|| V::Float(n.as_f64().unwrap_or(0.0)), V::Int),
            Value::String(s) => V::Str(s.clone()),
            Value::Array(list) => V::Arr(list.iter().enumerate().map(|(i, v)| (Key::Int(i as i64), V::from_json(v))).collect()),
            Value::Object(map) => {
                let mut items = Vec::new();
                for (k, v) in map {
                    arr_set(&mut items, Key::from_text(k), V::from_json(v));
                }
                V::Arr(items)
            }
        }
    }

    /// O valor como o `json_encode` do PHP o escreve (lista quando as chaves sao 0..n).
    pub fn to_json(&self) -> Value {
        match self {
            V::Null => Value::Null,
            V::Bool(b) => Value::Bool(*b),
            V::Int(i) => Value::from(*i),
            V::Float(f) => serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number),
            V::Str(s) => Value::String(s.clone()),
            V::Arr(items) => {
                let is_list = items.iter().enumerate().all(|(i, (k, _))| *k == Key::Int(i as i64));
                if is_list {
                    Value::Array(items.iter().map(|(_, v)| v.to_json()).collect())
                } else {
                    Value::Object(items.iter().map(|(k, v)| (k.text(), v.to_json())).collect::<Map<_, _>>())
                }
            }
        }
    }

    pub fn is_scalar_or_null(&self) -> bool {
        !matches!(self, V::Arr(_))
    }

    fn truthy(&self) -> bool {
        match self {
            V::Null => false,
            V::Bool(b) => *b,
            V::Int(i) => *i != 0,
            V::Float(f) => *f != 0.0,
            V::Str(s) => !s.is_empty() && s != "0",
            V::Arr(items) => !items.is_empty(),
        }
    }

    /// `(string) $v`; um array e erro ("Array to string conversion" vira excecao no Laravel).
    fn text(&self) -> Result<String, String> {
        Ok(match self {
            V::Null => String::new(),
            V::Bool(b) => if *b { "1".into() } else { String::new() },
            V::Int(i) => i.to_string(),
            V::Float(f) => float_text(*f),
            V::Str(s) => s.clone(),
            V::Arr(_) => return Err("Array to string conversion".into()),
        })
    }

    fn type_name(&self) -> &'static str {
        match self {
            V::Null => "null",
            V::Bool(_) => "bool",
            V::Int(_) => "int",
            V::Float(_) => "float",
            V::Str(_) => "string",
            V::Arr(_) => "array",
        }
    }

    /// `===` do PHP.
    pub fn identical(&self, other: &V) -> bool {
        match (self, other) {
            (V::Null, V::Null) => true,
            (V::Bool(a), V::Bool(b)) => a == b,
            (V::Int(a), V::Int(b)) => a == b,
            (V::Float(a), V::Float(b)) => a == b,
            (V::Str(a), V::Str(b)) => a == b,
            (V::Arr(a), V::Arr(b)) => a.len() == b.len() && a.iter().zip(b).all(|((ka, va), (kb, vb))| ka == kb && va.identical(vb)),
            _ => false,
        }
    }
}

/// Um float como o `(string)` do PHP 8 (`21.0` → "21", `0.1 + 0.2` → "0.30000000000000004").
fn float_text(f: f64) -> String {
    if f.is_nan() {
        return "NAN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "INF".into() } else { "-INF".into() };
    }
    if f.fract() == 0.0 && f.abs() < 1e15 {
        return format!("{}", f as i64);
    }
    let text = format!("{f}");
    if f.abs() >= 1e15 || (f != 0.0 && f.abs() < 1e-4) {
        // A notacao do PHP: 1.0E+20, 1.0E-5.
        let sci = format!("{f:e}");
        let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
        let mantissa = if mantissa.contains('.') { mantissa.to_owned() } else { format!("{mantissa}.0") };
        let exp: i32 = exp.parse().unwrap_or(0);
        return format!("{mantissa}E{}{}", if exp < 0 { '-' } else { '+' }, exp.abs());
    }
    text
}

/// Um numero do PHP para a aritmetica.
#[derive(Debug, Clone, Copy)]
enum Num {
    I(i64),
    F(f64),
}

impl Num {
    fn f(self) -> f64 {
        match self {
            Num::I(i) => i as f64,
            Num::F(f) => f,
        }
    }
    fn v(self) -> V {
        match self {
            Num::I(i) => V::Int(i),
            Num::F(f) => V::Float(f),
        }
    }
}

/// Um texto numerico do PHP (`" 12"`, `"1.5e3"`, `"12 "`); None se nao e.
fn numeric_text(s: &str) -> Option<Num> {
    if !crate::php::is_numeric(s) {
        return None;
    }
    let t = s.trim_matches([' ', '\t', '\n', '\r', '\u{b}', '\u{c}']);
    if !t.contains(['.', 'e', 'E']) {
        if let Ok(i) = t.parse::<i64>() {
            return Some(Num::I(i));
        }
    }
    t.parse::<f64>().ok().map(Num::F)
}

/// O operando de uma conta: `null` e 0, booleano 0/1, texto so se for numerico.
fn num(v: &V, op: &str, other: &V) -> Result<Num, String> {
    match v {
        V::Null => Ok(Num::I(0)),
        V::Bool(b) => Ok(Num::I(i64::from(*b))),
        V::Int(i) => Ok(Num::I(*i)),
        V::Float(f) => Ok(Num::F(*f)),
        V::Str(s) => numeric_text(s).ok_or_else(|| format!("Unsupported operand types: string {op} {}", other.type_name())),
        V::Arr(_) => Err(format!("Unsupported operand types: array {op} {}", other.type_name())),
    }
}

fn arith(op: &str, a: &V, b: &V) -> Result<V, String> {
    if op == "+" {
        if let (V::Arr(x), V::Arr(y)) = (a, b) {
            // A uniao de arrays: as chaves da esquerda ficam.
            let mut out = x.clone();
            for (k, v) in y {
                if !out.iter().any(|(ok, _)| ok == k) {
                    out.push((k.clone(), v.clone()));
                }
            }
            return Ok(V::Arr(out));
        }
    }
    let x = num(a, op, b)?;
    let y = num(b, op, a)?;
    Ok(match (op, x, y) {
        ("+", Num::I(p), Num::I(q)) => p.checked_add(q).map_or(V::Float(p as f64 + q as f64), V::Int),
        ("-", Num::I(p), Num::I(q)) => p.checked_sub(q).map_or(V::Float(p as f64 - q as f64), V::Int),
        ("*", Num::I(p), Num::I(q)) => p.checked_mul(q).map_or(V::Float(p as f64 * q as f64), V::Int),
        ("+", p, q) => V::Float(p.f() + q.f()),
        ("-", p, q) => V::Float(p.f() - q.f()),
        ("*", p, q) => V::Float(p.f() * q.f()),
        ("/", p, q) => {
            if q.f() == 0.0 {
                return Err("Division by zero.".into());
            }
            match (p, q) {
                (Num::I(p), Num::I(q)) if p % q == 0 => p.checked_div(q).map_or(V::Float(p as f64 / q as f64), V::Int),
                (p, q) => V::Float(p.f() / q.f()),
            }
        }
        ("%", p, q) => {
            let (p, q) = (int_of(p), int_of(q));
            if q == 0 {
                return Err("Modulo by zero.".into());
            }
            V::Int(p.checked_rem(q).unwrap_or(0))
        }
        ("**", Num::I(p), Num::I(q)) if q >= 0 => u32::try_from(q).ok().and_then(|q| p.checked_pow(q)).map_or(V::Float((p as f64).powf(q as f64)), V::Int),
        ("**", p, q) => V::Float(p.f().powf(q.f())),
        _ => return Err(format!("operador desconhecido {op}")),
    })
}

fn int_of(n: Num) -> i64 {
    match n {
        Num::I(i) => i,
        Num::F(f) => f as i64,
    }
}

fn bitwise(op: &str, a: &V, b: &V) -> Result<V, String> {
    let x = int_of(num(a, op, b)?);
    let y = int_of(num(b, op, a)?);
    Ok(V::Int(match op {
        "|" => x | y,
        "^" => x ^ y,
        "&" => x & y,
        "<<" => x.checked_shl(u32::try_from(y).map_err(|_| "Bit shift by negative number")?).unwrap_or(0),
        ">>" => x.checked_shr(u32::try_from(y).map_err(|_| "Bit shift by negative number")?).unwrap_or(if x < 0 { -1 } else { 0 }),
        _ => return Err(format!("operador desconhecido {op}")),
    }))
}

/// A comparacao solta do PHP 8 (`==`, `<`, `>`...). None: nao comparaveis (arrays diferentes).
fn compare(a: &V, b: &V) -> Option<Ordering> {
    use V::*;
    match (a, b) {
        (Null, Null) => Some(Ordering::Equal),
        (Bool(_), _) | (_, Bool(_)) | (Null, _) | (_, Null) if !matches!((a, b), (Null, Str(_)) | (Str(_), Null)) => Some(a.truthy().cmp(&b.truthy())),
        (Null, Str(s)) => Some(String::new().as_str().cmp(s.as_str())),
        (Str(s), Null) => Some(s.as_str().cmp("")),
        (Int(_) | Float(_), Int(_) | Float(_)) => num_cmp(a, b),
        (Int(_) | Float(_), Str(s)) => match numeric_text(s) {
            Some(n) => num_cmp(a, &n.v()),
            None => Some(a.text().ok()?.as_str().cmp(s.as_str())),
        },
        (Str(s), Int(_) | Float(_)) => compare(b, a).map(Ordering::reverse).or_else(|| Some(s.as_str().cmp(""))),
        (Str(x), Str(y)) => match (numeric_text(x), numeric_text(y)) {
            (Some(p), Some(q)) => num_cmp(&p.v(), &q.v()),
            _ => Some(x.as_str().cmp(y.as_str())),
        },
        (Arr(x), Arr(y)) => {
            if x.len() != y.len() {
                return Some(x.len().cmp(&y.len()));
            }
            for (k, v) in x {
                let other = y.iter().find(|(ok, _)| ok == k)?;
                match compare(v, &other.1)? {
                    Ordering::Equal => {}
                    ord => return Some(ord),
                }
            }
            Some(Ordering::Equal)
        }
        (Arr(_), _) => Some(Ordering::Greater),
        (_, Arr(_)) => Some(Ordering::Less),
        _ => None,
    }
}

fn num_cmp(a: &V, b: &V) -> Option<Ordering> {
    match (a, b) {
        (V::Int(x), V::Int(y)) => Some(x.cmp(y)),
        (V::Int(x), V::Float(y)) => (*x as f64).partial_cmp(y),
        (V::Float(x), V::Int(y)) => x.partial_cmp(&(*y as f64)),
        (V::Float(x), V::Float(y)) => x.partial_cmp(y),
        _ => None,
    }
}

fn loose_eq(a: &V, b: &V) -> bool {
    compare(a, b) == Some(Ordering::Equal)
}

// ── O lexer ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
enum Tok {
    Num(V),
    Str(String),
    Name(String),
    Op(String),
    Punct(String),
    Eof,
}

/// Os operadores na ordem do lexer do Symfony (os de palavra so com espaco/parentese em volta).
const WORD_OPS: [&str; 9] = ["starts with", "ends with", "contains", "matches", "not in", "not", "xor", "and", "or"];
const SYMBOL_OPS: [&str; 22] = ["===", "!==", "||", "&&", "==", "!=", ">=", "<=", "..", "**", "<<", ">>", "!", "|", "^", "&", "<", ">", "+", "-", "~", "*"];

fn lex(source: &str) -> Result<Vec<Tok>, String> {
    let text: String = source.chars().map(|c| if matches!(c, '\r' | '\n' | '\t' | '\u{b}' | '\u{c}') { ' ' } else { c }).collect();
    let s = text.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    let mut brackets: Vec<u8> = Vec::new();
    let boundary_before = |i: usize| i == 0 || s[i - 1] == b' ' || s[i - 1] == b'(';
    let boundary_after = |j: usize| j < s.len() && (s[j] == b' ' || s[j] == b'(');
    while i < s.len() {
        let c = s[i];
        if c == b' ' {
            i += 1;
            continue;
        }
        // Numero: 12, 1_000, 1.5, .5, 1e3 (um `..` nao e decimal).
        if c.is_ascii_digit() || (c == b'.' && i + 1 < s.len() && s[i + 1].is_ascii_digit()) {
            let start = i;
            let digits = |i: &mut usize| {
                let begin = *i;
                while *i < s.len() && (s[*i].is_ascii_digit() || (s[*i] == b'_' && *i > begin && *i + 1 < s.len() && s[*i + 1].is_ascii_digit())) {
                    *i += 1;
                }
            };
            let mut float = false;
            if c == b'.' {
                i += 1;
                digits(&mut i);
                float = true;
            } else {
                digits(&mut i);
                if i < s.len() && s[i] == b'.' && !(i + 1 < s.len() && s[i + 1] == b'.') {
                    i += 1;
                    float = true;
                    if i < s.len() && s[i].is_ascii_digit() {
                        digits(&mut i);
                    }
                }
            }
            if i < s.len() && (s[i] == b'e' || s[i] == b'E') {
                let mut j = i + 1;
                if j < s.len() && (s[j] == b'+' || s[j] == b'-') {
                    j += 1;
                }
                if j < s.len() && s[j].is_ascii_digit() {
                    i = j;
                    digits(&mut i);
                    float = true;
                }
            }
            let raw: String = text[start..i].chars().filter(|c| *c != '_').collect();
            let value = if float {
                V::Float(raw.parse::<f64>().map_err(|e| e.to_string())?)
            } else {
                raw.parse::<i64>().map_or_else(|_| V::Float(raw.parse::<f64>().unwrap_or(0.0)), V::Int)
            };
            out.push(Tok::Num(value));
            continue;
        }
        if b"([{".contains(&c) {
            brackets.push(c);
            out.push(Tok::Punct((c as char).to_string()));
            i += 1;
            continue;
        }
        if b")]}".contains(&c) {
            let open = brackets.pop().ok_or_else(|| format!("Unexpected \"{}\".", c as char))?;
            let want = match open {
                b'(' => b')',
                b'[' => b']',
                _ => b'}',
            };
            if c != want {
                return Err(format!("Unclosed \"{}\".", open as char));
            }
            out.push(Tok::Punct((c as char).to_string()));
            i += 1;
            continue;
        }
        if c == b'"' || c == b'\'' {
            let mut j = i + 1;
            while j < s.len() && s[j] != c {
                j += if s[j] == b'\\' { 2 } else { 1 };
            }
            if j >= s.len() {
                return Err(format!("Unexpected character \"{}\".", c as char));
            }
            out.push(Tok::Str(stripcslashes(&text[i + 1..j])));
            i = j + 1;
            continue;
        }
        if text[i..].starts_with("/*") {
            let end = text[i + 2..].find("*/").ok_or("Unexpected character \"/\".")?;
            i += end + 4;
            continue;
        }
        if let Some(op) = WORD_OPS.iter().find(|op| text[i..].starts_with(**op) && boundary_before(i) && boundary_after(i + op.len())) {
            out.push(Tok::Op((*op).to_owned()));
            i += op.len();
            continue;
        }
        if let Some(op) = SYMBOL_OPS.iter().find(|op| text[i..].starts_with(**op)) {
            out.push(Tok::Op((*op).to_owned()));
            i += op.len();
            continue;
        }
        if text[i..].starts_with("in") && boundary_before(i) && boundary_after(i + 2) {
            out.push(Tok::Op("in".into()));
            i += 2;
            continue;
        }
        if c == b'/' || c == b'%' {
            out.push(Tok::Op((c as char).to_string()));
            i += 1;
            continue;
        }
        if c == b'?' && s.get(i + 1) == Some(&b'.') {
            out.push(Tok::Punct("?.".into()));
            i += 2;
            continue;
        }
        if c == b'?' && s.get(i + 1) == Some(&b'?') {
            out.push(Tok::Punct("??".into()));
            i += 2;
            continue;
        }
        if b".,?:".contains(&c) {
            out.push(Tok::Punct((c as char).to_string()));
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' || c >= 0x7f {
            let start = i;
            while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == b'_' || s[i] >= 0x7f) {
                i += 1;
            }
            out.push(Tok::Name(text[start..i].to_owned()));
            continue;
        }
        return Err(format!("Unexpected character \"{}\".", c as char));
    }
    if let Some(open) = brackets.pop() {
        return Err(format!("Unclosed \"{}\".", open as char));
    }
    out.push(Tok::Eof);
    Ok(out)
}

/// O `stripcslashes` do PHP (os escapes de um literal do Symfony).
fn stripcslashes(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('a') => out.push('\u{7}'),
            Some('v') => out.push('\u{b}'),
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some('x') => {
                let mut hex = String::new();
                while hex.len() < 2 && chars.peek().is_some_and(char::is_ascii_hexdigit) {
                    hex.push(chars.next().unwrap_or('0'));
                }
                match u8::from_str_radix(&hex, 16) {
                    Ok(b) => out.push(char::from(b)),
                    Err(_) => out.push('x'),
                }
            }
            Some(d) if d.is_digit(8) => {
                let mut oct = d.to_string();
                while oct.len() < 3 && chars.peek().is_some_and(|c| c.is_digit(8)) {
                    oct.push(chars.next().unwrap_or('0'));
                }
                out.push(char::from(u8::from_str_radix(&oct, 8).unwrap_or(0)));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

// ── O parser (o do Symfony: precedencia por operador) ───────────────────────

#[derive(Debug, Clone)]
enum Node {
    Const(V),
    Name(String),
    /// Um nome desconhecido seguido de `??`: vale null.
    MissingName,
    Unary(String, Box<Node>),
    Binary(String, Box<Node>, Box<Node>),
    Cond(Box<Node>, Box<Node>, Box<Node>),
    Coalesce(Box<Node>, Box<Node>),
    Array(Vec<(Option<Node>, Node)>),
    Item(Box<Node>, Box<Node>),
    Attr { node: Box<Node>, name: String, null_safe: bool, call: bool },
    Call(String, Vec<Node>),
}

const VARIABLES: [&str; 2] = ["data", "value"];
const FUNCTIONS: [&str; 6] = ["merge", "now", "upper", "lower", "slug", "uuid"];

fn binary_precedence(op: &str) -> Option<(u16, bool)> {
    // (precedencia, associa a esquerda)
    Some(match op {
        "or" | "||" => (10, true),
        "xor" => (12, true),
        "and" | "&&" => (15, true),
        "|" => (16, true),
        "^" => (17, true),
        "&" => (18, true),
        "==" | "===" | "!=" | "!==" | "<" | ">" | ">=" | "<=" | "not in" | "in" | "contains" | "starts with" | "ends with" | "matches" => (20, true),
        ".." | "<<" | ">>" => (25, true),
        "+" | "-" => (30, true),
        "~" => (40, true),
        "*" | "/" | "%" => (60, true),
        "**" => (200, false),
        _ => return None,
    })
}

fn unary_precedence(op: &str) -> Option<u16> {
    match op {
        "not" | "!" => Some(50),
        "-" | "+" | "~" => Some(500),
        _ => None,
    }
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
}

impl Parser {
    fn cur(&self) -> &Tok {
        &self.toks[self.at]
    }
    fn next(&mut self) -> Tok {
        let t = self.toks[self.at].clone();
        if self.at + 1 < self.toks.len() {
            self.at += 1;
        }
        t
    }
    fn punct(&self, p: &str) -> bool {
        matches!(self.cur(), Tok::Punct(x) if x == p)
    }
    fn expect(&mut self, p: &str, message: &str) -> Result<(), String> {
        if self.punct(p) {
            self.next();
            Ok(())
        } else {
            Err(message.to_owned())
        }
    }

    fn expression(&mut self, precedence: u16) -> Result<Node, String> {
        let mut expr = self.primary()?;
        loop {
            let Tok::Op(op) = self.cur().clone() else { break };
            let Some((prec, left)) = binary_precedence(&op) else { break };
            if prec < precedence {
                break;
            }
            self.next();
            let right = self.expression(if left { prec + 1 } else { prec })?;
            expr = Node::Binary(op, Box::new(expr), Box::new(right));
        }
        if precedence == 0 {
            return self.conditional(expr);
        }
        Ok(expr)
    }

    fn conditional(&mut self, mut expr: Node) -> Result<Node, String> {
        while self.punct("??") {
            self.next();
            let right = self.expression(0)?;
            expr = Node::Coalesce(Box::new(expr), Box::new(right));
        }
        while self.punct("?") {
            self.next();
            if self.punct(":") {
                self.next();
                let other = self.expression(0)?;
                expr = Node::Cond(Box::new(expr.clone()), Box::new(expr), Box::new(other));
            } else {
                let yes = self.expression(0)?;
                let no = if self.punct(":") {
                    self.next();
                    self.expression(0)?
                } else {
                    Node::Const(V::Null)
                };
                expr = Node::Cond(Box::new(expr), Box::new(yes), Box::new(no));
            }
        }
        Ok(expr)
    }

    fn primary(&mut self) -> Result<Node, String> {
        if let Tok::Op(op) = self.cur().clone() {
            if let Some(prec) = unary_precedence(&op) {
                self.next();
                let inner = self.expression(prec)?;
                return self.postfix(Node::Unary(op, Box::new(inner)));
            }
        }
        if self.punct("(") {
            self.next();
            let inner = self.expression(0)?;
            self.expect(")", "An opened parenthesis is not properly closed")?;
            return self.postfix(inner);
        }
        let node = match self.next() {
            Tok::Name(name) => match name.as_str() {
                "true" | "TRUE" => return Ok(Node::Const(V::Bool(true))),
                "false" | "FALSE" => return Ok(Node::Const(V::Bool(false))),
                "null" | "NULL" => return Ok(Node::Const(V::Null)),
                _ if self.punct("(") => {
                    if !FUNCTIONS.contains(&name.as_str()) {
                        return Err(format!("The function \"{name}\" does not exist."));
                    }
                    Node::Call(name, self.arguments()?)
                }
                _ if VARIABLES.contains(&name.as_str()) => Node::Name(name),
                _ if self.punct("??") => return Ok(Node::MissingName),
                _ => return Err(format!("Variable \"{name}\" is not valid.")),
            },
            Tok::Num(v) => return Ok(Node::Const(v)),
            Tok::Str(s) => return Ok(Node::Const(V::Str(s))),
            Tok::Punct(p) if p == "[" => self.list()?,
            Tok::Punct(p) if p == "{" => self.hash()?,
            other => return Err(format!("Unexpected token {other:?}.")),
        };
        self.postfix(node)
    }

    fn list(&mut self) -> Result<Node, String> {
        let mut items = Vec::new();
        let mut first = true;
        while !self.punct("]") {
            if !first {
                self.expect(",", "An array element must be followed by a comma")?;
                if self.punct("]") {
                    break;
                }
            }
            first = false;
            items.push((None, self.expression(0)?));
        }
        self.expect("]", "An opened array is not properly closed")?;
        Ok(Node::Array(items))
    }

    fn hash(&mut self) -> Result<Node, String> {
        let mut items = Vec::new();
        let mut first = true;
        while !self.punct("}") {
            if !first {
                self.expect(",", "A hash value must be followed by a comma")?;
                if self.punct("}") {
                    break;
                }
            }
            first = false;
            let key = match self.cur().clone() {
                Tok::Str(s) | Tok::Name(s) => {
                    self.next();
                    Node::Const(V::Str(s))
                }
                Tok::Num(n) => {
                    self.next();
                    Node::Const(n)
                }
                Tok::Punct(p) if p == "(" => self.expression(0)?,
                _ => return Err("A hash key must be a quoted string, a number, a name, or an expression enclosed in parentheses".into()),
            };
            self.expect(":", "A hash key must be followed by a colon (:)")?;
            let value = self.expression(0)?;
            items.push((Some(key), value));
        }
        self.expect("}", "An opened hash is not properly closed")?;
        Ok(Node::Array(items))
    }

    fn arguments(&mut self) -> Result<Vec<Node>, String> {
        self.expect("(", "A list of arguments must begin with an opening parenthesis")?;
        let mut args = Vec::new();
        while !self.punct(")") {
            if !args.is_empty() {
                self.expect(",", "Arguments must be separated by a comma")?;
            }
            args.push(self.expression(0)?);
        }
        self.expect(")", "A list of arguments must be closed by a parenthesis")?;
        Ok(args)
    }

    fn postfix(&mut self, mut node: Node) -> Result<Node, String> {
        loop {
            if self.punct(".") || self.punct("?.") {
                let null_safe = self.punct("?.");
                self.next();
                let name = match self.next() {
                    Tok::Name(n) => n,
                    Tok::Op(o) if o.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => o,
                    _ => return Err("Expected name.".into()),
                };
                let call = self.punct("(");
                if call {
                    self.arguments()?;
                }
                node = Node::Attr { node: Box::new(node), name, null_safe, call };
            } else if self.punct("[") {
                self.next();
                let key = self.expression(0)?;
                self.expect("]", "Unexpected token")?;
                node = Node::Item(Box::new(node), Box::new(key));
            } else {
                return Ok(node);
            }
        }
    }
}

// ── A avaliacao ─────────────────────────────────────────────────────────────

/// Avalia `source` com as variaveis `data` e `value`. Erro: a formula nao vale (o PHP registra
/// e deixa o formulario como esta).
pub fn evaluate(source: &str, data: &V, value: &V) -> Result<V, String> {
    let toks = lex(source)?;
    let mut parser = Parser { toks, at: 0 };
    let tree = parser.expression(0)?;
    if !matches!(parser.cur(), Tok::Eof) {
        return Err(format!("Unexpected token {:?}.", parser.cur()));
    }
    let env = Env { data, value };
    env.eval(&tree, false)
}

struct Env<'a> {
    data: &'a V,
    value: &'a V,
}

impl Env<'_> {
    /// `soft`: dentro do lado esquerdo de um `??` (chave que falta vale null).
    fn eval(&self, node: &Node, soft: bool) -> Result<V, String> {
        match node {
            Node::Const(v) => Ok(v.clone()),
            Node::Name(n) => Ok(if n == "data" { self.data.clone() } else { self.value.clone() }),
            Node::MissingName => Ok(V::Null),
            Node::Unary(op, inner) => {
                let v = self.eval(inner, false)?;
                match op.as_str() {
                    "not" | "!" => Ok(V::Bool(!v.truthy())),
                    "-" => arith("*", &v, &V::Int(-1)).map(|r| if let (V::Int(0), V::Float(_)) = (&r, &v) { V::Float(-0.0) } else { r }),
                    "+" => num(&v, "+", &V::Null).map(Num::v),
                    "~" => Ok(V::Int(!int_of(num(&v, "~", &V::Null)?))),
                    _ => Err(format!("operador desconhecido {op}")),
                }
            }
            Node::Binary(op, left, right) => self.binary(op, left, right),
            Node::Cond(test, yes, no) => {
                if self.eval(test, false)?.truthy() {
                    self.eval(yes, false)
                } else {
                    self.eval(no, false)
                }
            }
            Node::Coalesce(left, right) => match self.eval(left, true)? {
                V::Null => self.eval(right, false),
                v => Ok(v),
            },
            Node::Array(items) => {
                let mut out: Vec<(Key, V)> = Vec::new();
                for (key, value) in items {
                    let v = self.eval(value, false)?;
                    let k = match key {
                        Some(k) => Key::of(&self.eval(k, false)?)?,
                        None => Key::Int(next_index(&out)),
                    };
                    arr_set(&mut out, k, v);
                }
                Ok(V::Arr(out))
            }
            Node::Item(target, key) => {
                let container = self.eval(target, soft)?;
                let key = self.eval(key, false)?;
                match container {
                    V::Arr(items) => {
                        let key = Key::of(&key)?;
                        match items.into_iter().find(|(k, _)| *k == key) {
                            Some((_, v)) => Ok(v),
                            None if soft => Ok(V::Null),
                            None => Err(format!("Undefined array key \"{}\"", key.text())),
                        }
                    }
                    V::Null if soft => Ok(V::Null),
                    _ => Err("Unable to get an item of non-array.".into()),
                }
            }
            Node::Attr { node, name, null_safe, call } => {
                let target = self.eval(node, soft)?;
                if matches!(target, V::Null) && (*null_safe || soft) {
                    return Ok(V::Null);
                }
                // Dado nunca e objeto: nao ha propriedade nem metodo para chamar.
                Err(if *call { format!("Unable to call method \"{name}\" of non-object.") } else { format!("Unable to get property \"{name}\" of non-object.") })
            }
            Node::Call(name, args) => {
                let args: Vec<V> = args.iter().map(|a| self.eval(a, false)).collect::<Result<_, _>>()?;
                call(name, &args)
            }
        }
    }

    fn binary(&self, op: &str, left: &Node, right: &Node) -> Result<V, String> {
        let a = self.eval(left, false)?;
        match op {
            "or" | "||" => return Ok(V::Bool(a.truthy() || self.eval(right, false)?.truthy())),
            "and" | "&&" => return Ok(V::Bool(a.truthy() && self.eval(right, false)?.truthy())),
            "xor" => return Ok(V::Bool(a.truthy() ^ self.eval(right, false)?.truthy())),
            _ => {}
        }
        let b = self.eval(right, false)?;
        Ok(match op {
            "in" | "not in" => {
                let V::Arr(items) = &b else { return Err("in_array(): Argument #2 ($haystack) must be of type array".into()) };
                let found = items.iter().any(|(_, v)| v.identical(&a));
                V::Bool(if op == "in" { found } else { !found })
            }
            "contains" => V::Bool(b.text().map(|n| a.text().map(|h| h.contains(&n)))??),
            "starts with" => V::Bool(b.text().map(|n| a.text().map(|h| h.starts_with(&n)))??),
            "ends with" => V::Bool(b.text().map(|n| a.text().map(|h| h.ends_with(&n)))??),
            "matches" => V::Int(i64::from(php_regex(&b.text()?)?.is_match(&a.text()?))),
            "==" => V::Bool(loose_eq(&a, &b)),
            "!=" => V::Bool(!loose_eq(&a, &b)),
            "===" => V::Bool(a.identical(&b)),
            "!==" => V::Bool(!a.identical(&b)),
            "<" => V::Bool(compare(&a, &b) == Some(Ordering::Less)),
            ">" => V::Bool(compare(&a, &b) == Some(Ordering::Greater)),
            "<=" => V::Bool(matches!(compare(&a, &b), Some(Ordering::Less | Ordering::Equal))),
            ">=" => V::Bool(matches!(compare(&a, &b), Some(Ordering::Greater | Ordering::Equal))),
            "~" => V::Str(a.text()? + &b.text()?),
            ".." => {
                let (from, to) = (int_of(num(&a, "..", &b)?), int_of(num(&b, "..", &a)?));
                if (to - from).unsigned_abs() > 100_000 {
                    return Err("range(): intervalo grande demais".into());
                }
                let values: Vec<i64> = if from <= to { (from..=to).collect() } else { (to..=from).rev().collect() };
                V::Arr(values.into_iter().enumerate().map(|(i, v)| (Key::Int(i as i64), V::Int(v))).collect())
            }
            "|" | "^" | "&" | "<<" | ">>" => bitwise(op, &a, &b)?,
            _ => arith(op, &a, &b)?,
        })
    }
}

/// O padrao do `matches` (com os delimitadores do PHP: `/^\d+$/i`).
fn php_regex(pattern: &str) -> Result<regex::Regex, String> {
    let invalid = || format!("Regexp \"{pattern}\" passed to \"matches\" is not valid");
    let delim = pattern.chars().next().filter(|c| !c.is_ascii_alphanumeric() && *c != '\\' && !c.is_whitespace()).ok_or_else(invalid)?;
    let close = match delim {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '<' => '>',
        d => d,
    };
    let end = pattern.rfind(close).filter(|e| *e > 0).ok_or_else(invalid)?;
    let body = &pattern[delim.len_utf8()..end];
    let flags: String = pattern[end + close.len_utf8()..].chars().filter(|f| "imsxu".contains(*f)).filter(|f| *f != 'u').collect();
    let source = if flags.is_empty() { body.to_owned() } else { format!("(?{flags}){body}") };
    regex::Regex::new(&source).map_err(|_| invalid())
}

fn arg_text(name: &str, args: &[V]) -> Result<String, String> {
    args.first().ok_or_else(|| format!("Too few arguments to function {name}()"))?.text()
}

fn call(name: &str, args: &[V]) -> Result<V, String> {
    match name {
        "merge" => {
            let mut out: Vec<(Key, V)> = Vec::new();
            for arg in args {
                // `(array) $x`: um escalar vira [x]; null vira [].
                let items = match arg {
                    V::Arr(items) => items.clone(),
                    V::Null => Vec::new(),
                    other => vec![(Key::Int(0), other.clone())],
                };
                for (k, v) in items {
                    match k {
                        Key::Int(_) => {
                            let i = next_index(&out);
                            out.push((Key::Int(i), v));
                        }
                        key => arr_set(&mut out, key, v),
                    }
                }
            }
            Ok(V::Arr(out))
        }
        "now" => Ok(V::Str(laravel::now().strftime("%Y-%m-%d %H:%M:%S").to_string())),
        "upper" => Ok(V::Str(arg_text(name, args)?.to_uppercase())),
        "lower" => Ok(V::Str(arg_text(name, args)?.to_lowercase())),
        "slug" => Ok(V::Str(slug(&arg_text(name, args)?))),
        "uuid" => Ok(V::Str(uuid())),
        other => Err(format!("The function \"{other}\" does not exist.")),
    }
}

/// `Str::slug($title)`: transliterado para ASCII, `@` vira `-at-`, minusculas, o resto vira `-`.
pub fn slug(title: &str) -> String {
    let ascii: String = title.chars().map(transliterate).collect();
    let dashed = ascii.replace('_', "-").replace('@', "-at-").to_lowercase();
    let kept: String = dashed.chars().filter(|c| *c == '-' || c.is_alphanumeric() || c.is_whitespace()).collect();
    let mut out = String::new();
    for c in kept.chars() {
        if c == '-' || c.is_whitespace() {
            if !out.ends_with('-') {
                out.push('-');
            }
        } else {
            out.push(c);
        }
    }
    out.trim_matches('-').to_owned()
}

fn transliterate(c: char) -> String {
    let plain = match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => "a",
        'Á' | 'À' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' => "A",
        'é' | 'è' | 'ê' | 'ë' | 'ē' => "e",
        'É' | 'È' | 'Ê' | 'Ë' | 'Ē' => "E",
        'í' | 'ì' | 'î' | 'ï' | 'ī' => "i",
        'Í' | 'Ì' | 'Î' | 'Ï' | 'Ī' => "I",
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => "o",
        'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' => "O",
        'ú' | 'ù' | 'û' | 'ü' | 'ū' => "u",
        'Ú' | 'Ù' | 'Û' | 'Ü' | 'Ū' => "U",
        'ç' => "c",
        'Ç' => "C",
        'ñ' => "n",
        'Ñ' => "N",
        'ý' | 'ÿ' => "y",
        'Ý' => "Y",
        'ß' => "ss",
        'æ' => "ae",
        'Æ' => "AE",
        'œ' => "oe",
        'Œ' => "OE",
        c if c.is_ascii() => return c.to_string(),
        // Sem transliteracao conhecida: some (o ASCII do Laravel tambem tira).
        _ => "",
    };
    plain.to_owned()
}

/// `Str::uuid()`: um UUID v4.
fn uuid() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("gerador do sistema");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(source: &str, data: Value) -> Result<Value, String> {
        let data = V::from_json(&data);
        evaluate(source, &data, &V::Null).map(|v| v.to_json())
    }

    #[test]
    fn campo_calculado_como_o_php() {
        let data = json!({"qty": "3", "price": "10.50", "total": null});
        // O exemplo da doc do PHP.
        assert_eq!(run("merge(data, {'total': data['qty'] * data['price']})", data.clone()).unwrap()["total"], json!(31.5));
        assert_eq!(run("data['qty'] * 2", data.clone()).unwrap(), json!(6), "texto inteiro vira int");
        assert_eq!(run("data['total'] * 2", data.clone()).unwrap(), json!(0), "null vira 0");
        assert_eq!(run("7 / 2", json!({})).unwrap(), json!(3.5));
        assert_eq!(run("8 / 2", json!({})).unwrap(), json!(4), "divisao exata entre inteiros da inteiro");
        assert_eq!(run("2 ** 3 ** 2", json!({})).unwrap(), json!(512), "** associa a direita");
        assert_eq!(run("1 + 2 * 3", json!({})).unwrap(), json!(7));
        assert_eq!(run("-2 ** 2", json!({})).unwrap(), json!(4), "o unario do Symfony liga mais forte que **");
        assert_eq!(run("'a' ~ 1 ~ 2.50", json!({})).unwrap(), json!("a12.5"));
        assert_eq!(run("data['qty'] > 2 ? 'muito' : 'pouco'", data.clone()).unwrap(), json!("muito"));
        assert_eq!(run("data['nada'] ?? 'x'", data.clone()).unwrap(), json!("x"));
        assert_eq!(run("data['nada']?.x ?? 'y'", data.clone()).unwrap(), json!("y"));
        assert_eq!(run("data['qty'] ?: 0", data.clone()).unwrap(), json!("3"));
        assert_eq!(run("'3' in ['3', 4]", json!({})).unwrap(), json!(true), "in e estrito");
        assert_eq!(run("3 in ['3']", json!({})).unwrap(), json!(false));
        assert_eq!(run("'10' == '1e1'", json!({})).unwrap(), json!(true), "textos numericos comparam como numero");
        assert_eq!(run("'abc' starts with 'a' and not ('abc' ends with 'x')", json!({})).unwrap(), json!(true));
        assert_eq!(run("'ABC-12' matches '/^[A-Z]+-\\\\d+$/'", json!({})).unwrap(), json!(1));
        assert_eq!(run("1..3", json!({})).unwrap(), json!([1, 2, 3]));
        assert_eq!(run("upper('ação') ~ lower('X')", json!({})).unwrap(), json!("AÇÃOx"));
        assert_eq!(run("slug('Olá Mundo @ Ptah_2026!')", json!({})).unwrap(), json!("ola-mundo-at-ptah-2026"));
        assert_eq!(run("{'a': 1, b: 2, (1 + 1): 3}", json!({})).unwrap(), json!({"a": 1, "b": 2, "2": 3}));
        assert_eq!(run("merge(data, {'qty': 9})", json!({"qty": 1, "x": 2})).unwrap(), json!({"qty": 9, "x": 2}));
        assert_eq!(run("9223372036854775807 + 1", json!({})).unwrap(), json!(9.223372036854776e18), "estouro vira float");
        assert_eq!(uuid().len(), 36);
    }

    #[test]
    fn erros_nao_viram_valor() {
        let data = json!({"qty": "", "name": "abc"});
        assert!(run("data['qty'] * 2", data.clone()).is_err(), "texto vazio numa conta e erro no PHP 8");
        assert!(run("data['name'] + 1", data.clone()).is_err());
        assert!(run("data['falta']", data.clone()).is_err(), "chave que falta e erro (aviso vira excecao)");
        assert!(run("1 / 0", json!({})).is_err());
        assert!(run("data.qty", data.clone()).is_err(), "dado nao e objeto");
        assert!(run("data.save()", data.clone()).is_err());
        assert!(run("system('ls')", json!({})).is_err(), "so as funcoes registradas");
        assert!(run("record", json!({})).is_err(), "so data e value");
        assert!(run("(1 + 2", json!({})).is_err());
        assert!(run("1 +", json!({})).is_err());
        assert!(run("'a' ~ [1]", json!({})).is_err());
    }
}
