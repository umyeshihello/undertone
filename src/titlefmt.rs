//! Title formatting: `%field%`, `[optional]`, `'literal'` and `$function(args)`.
//!
//! Every expression yields text plus a truth value. A field is true when it exists; a
//! `[section]` prints only if something inside it was true.

use crate::track::Track;

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Text(String),
    Field(String),
    Optional(Vec<Node>),
    Call(String, Vec<Vec<Node>>),
}

/// A compiled pattern. Parsing never fails: malformed input renders as an inline error.
#[derive(Clone, Debug, PartialEq)]
pub struct Format(Vec<Node>);

/// Values that depend on the player rather than on the track.
#[derive(Clone, Default)]
pub struct Env {
    pub vars: Vec<(&'static str, String)>,
}

struct Parser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
}

impl Parser<'_> {
    fn sequence(&mut self, stops: &[char]) -> Vec<Node> {
        let mut out = Vec::new();
        let mut text = String::new();
        while let Some(&c) = self.chars.peek() {
            if stops.contains(&c) {
                break;
            }
            self.chars.next();
            let node = match c {
                '%' => {
                    let name = self.until('%');
                    if name.is_empty() {
                        text.push('%');
                        continue;
                    }
                    Node::Field(name.to_uppercase())
                }
                '\'' => {
                    let s = self.until('\'');
                    text.push_str(if s.is_empty() { "'" } else { &s });
                    continue;
                }
                '[' => {
                    let inner = self.sequence(&[']']);
                    self.chars.next();
                    Node::Optional(inner)
                }
                '$' => {
                    let mut name = String::new();
                    while let Some(&c) = self.chars.peek() {
                        if !(c.is_ascii_alphanumeric() || c == '_') {
                            break;
                        }
                        name.push(c);
                        self.chars.next();
                    }
                    if self.chars.peek() != Some(&'(') {
                        text.push('$');
                        text.push_str(&name);
                        continue;
                    }
                    self.chars.next();
                    let mut args = Vec::new();
                    loop {
                        args.push(self.sequence(&[',', ')']));
                        if self.chars.next() != Some(',') {
                            break;
                        }
                    }
                    if args.len() == 1 && args[0].is_empty() {
                        args.clear();
                    }
                    Node::Call(name.to_lowercase(), args)
                }
                '\n' | '\r' => continue,
                c => {
                    text.push(c);
                    continue;
                }
            };
            if !text.is_empty() {
                out.push(Node::Text(std::mem::take(&mut text)));
            }
            out.push(node);
        }
        if !text.is_empty() {
            out.push(Node::Text(text));
        }
        out
    }

    fn until(&mut self, end: char) -> String {
        self.chars.by_ref().take_while(|c| *c != end).collect()
    }
}

type Value = (String, bool);

impl Format {
    pub fn new(pattern: &str) -> Self {
        let mut parser = Parser { chars: pattern.chars().peekable() };
        Format(parser.sequence(&[]))
    }

    pub fn eval(&self, track: &Track, env: &Env) -> String {
        seq(&self.0, track, env).0
    }
}

fn seq(nodes: &[Node], t: &Track, env: &Env) -> Value {
    let mut out = String::new();
    let mut truth = false;
    for node in nodes {
        let (s, b) = match node {
            Node::Text(s) => (s.clone(), false),
            Node::Field(name) => {
                let var = env.vars.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
                match var.filter(|v| !v.is_empty()).or_else(|| t.field(name)) {
                    Some(v) => (v, true),
                    None => ("?".into(), false),
                }
            }
            Node::Optional(inner) => {
                let (s, b) = seq(inner, t, env);
                if b { (s, true) } else { (String::new(), false) }
            }
            Node::Call(name, args) => call(name, args, t, env),
        };
        out.push_str(&s);
        truth |= b;
    }
    (out, truth)
}

fn int(s: &str) -> i64 {
    let s = s.trim();
    let end = s
        .char_indices()
        .find(|(i, c)| !(c.is_ascii_digit() || (*i == 0 && *c == '-')))
        .map_or(s.len(), |(i, _)| i);
    s[..end].parse().unwrap_or(0)
}

fn call(name: &str, args: &[Vec<Node>], t: &Track, env: &Env) -> Value {
    let val = |i: usize| args.get(i).map(|a| seq(a, t, env)).unwrap_or_default();
    let s = |i: usize| val(i).0;
    let n = |i: usize| int(&s(i));
    // `clamp` keeps absurd widths in a pattern from allocating without bound.
    let width = |i: usize| n(i).clamp(0, 4096) as usize;
    let flag = |b: bool| (String::new(), b);
    let keep = |text: String| (text, val(0).1);
    let fold = |f: fn(i64, i64) -> Option<i64>| {
        let mut it = (0..args.len()).map(n);
        let first = it.next().unwrap_or(0);
        (it.try_fold(first, f).unwrap_or(0).to_string(), true)
    };
    match (name, args.len()) {
        ("if", 2 | 3) => {
            if val(0).1 { val(1) } else { val(2) }
        }
        ("if2", 2) => {
            let a = val(0);
            if a.1 { a } else { val(1) }
        }
        ("if3", 1..) => {
            for i in 0..args.len() - 1 {
                let v = val(i);
                if v.1 {
                    return v;
                }
            }
            val(args.len() - 1)
        }
        ("ifequal", 4) => if n(0) == n(1) { val(2) } else { val(3) },
        ("ifgreater", 4) => if n(0) > n(1) { val(2) } else { val(3) },
        ("iflonger", 4) => if s(0).chars().count() > width(1) { val(2) } else { val(3) },
        ("select", 2..) => {
            let i = n(0);
            if i >= 1 && (i as usize) < args.len() { val(i as usize) } else { Value::default() }
        }
        ("and", _) => flag((0..args.len()).all(|i| val(i).1)),
        ("or", _) => flag((0..args.len()).any(|i| val(i).1)),
        ("not", 1) => flag(!val(0).1),
        ("strcmp", 2) => flag(s(0) == s(1)),
        ("stricmp", 2) => flag(s(0).to_lowercase() == s(1).to_lowercase()),
        ("greater", 2) => flag(n(0) > n(1)),
        ("add", 1..) => fold(i64::checked_add),
        ("sub", 1..) => fold(i64::checked_sub),
        ("mul", 1..) => fold(i64::checked_mul),
        ("div", 2..) => fold(i64::checked_div),
        ("mod", 2) => fold(i64::checked_rem),
        ("min", 1..) => fold(|a, b| Some(a.min(b))),
        ("max", 1..) => fold(|a, b| Some(a.max(b))),
        ("num", 2) => keep(format!("{:0w$}", n(0), w = width(1))),
        ("upper", 1) => keep(s(0).to_uppercase()),
        ("lower", 1) => keep(s(0).to_lowercase()),
        ("caps", 1) => {
            let mut start = true;
            keep(s(0).chars().flat_map(|c| {
                let up = start;
                start = c.is_whitespace() || "-/([".contains(c);
                if up { c.to_uppercase().collect::<Vec<_>>() } else { c.to_lowercase().collect() }
            }).collect())
        }
        ("len", 1) => (s(0).chars().count().to_string(), true),
        ("left" | "cut", 2) => keep(s(0).chars().take(width(1)).collect()),
        ("right", 2) => {
            let v = s(0);
            keep(v.chars().skip(v.chars().count().saturating_sub(width(1))).collect())
        }
        ("substr", 3) => {
            let from = width(1).max(1);
            keep(s(0).chars().skip(from - 1).take((width(2) + 1).saturating_sub(from)).collect())
        }
        ("pad", 2) => keep(format!("{:<w$}", s(0), w = width(1))),
        ("pad_right", 2) => keep(format!("{:>w$}", s(0), w = width(1))),
        ("repeat", 2) => keep(s(0).repeat(width(1).min(256))),
        ("replace", 3..) => {
            let mut v = s(0);
            for pair in (1..args.len() - 1).step_by(2) {
                let from = s(pair);
                if !from.is_empty() {
                    v = v.replace(&from, &s(pair + 1));
                }
            }
            keep(v)
        }
        ("trim", 1) => keep(s(0).trim().to_owned()),
        ("strstr", 2) => {
            let hay = s(0);
            let at = hay.find(&s(1)).map(|b| hay[..b].chars().count() + 1);
            (at.unwrap_or(0).to_string(), at.is_some())
        }
        ("abbr", 1) => keep(
            s(0).split_whitespace()
                .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
                .collect(),
        ),
        ("swapprefix", 1) => {
            let v = s(0);
            let hit = ["The ", "A "].iter().find(|p| {
                v.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p))
            });
            keep(hit.map_or(v.clone(), |p| format!("{}, {}", &v[p.len()..], p.trim())))
        }
        ("char", 1) => (char::from_u32(n(0).max(0) as u32).map(String::from).unwrap_or_default(), false),
        ("crlf", 0) => ("\n".into(), false),
        ("tab", 0) => ("\t".into(), false),
        ("meta", 1) => match t.tag(&s(0).to_uppercase()) {
            Some(v) => (v, true),
            None => ("?".into(), false),
        },
        _ => (format!("[bad call: ${name}]"), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(p: &str) -> String {
        let mut t = Track { duration: 200.0, ..Default::default() };
        for (k, v) in [("ARTIST", "The Test Band"), ("TITLE", "one two"), ("TRACKNUMBER", "3/12")] {
            t.tags.insert(k.into(), vec![v.into()]);
        }
        Format::new(p).eval(&t, &Env::default())
    }

    #[test]
    fn fields_and_sections() {
        assert_eq!(eval("%artist% - %title%"), "The Test Band - one two");
        assert_eq!(eval("[%album% - ]%title%"), "one two");
        assert_eq!(eval("%album%"), "?");
        assert_eq!(eval("%tracknumber%. '%raw%' ''"), "03. %raw% '");
        assert_eq!(eval("%length%"), "3:20");
    }

    #[test]
    fn functions() {
        assert_eq!(eval("$if(%album%,yes,no)"), "no");
        assert_eq!(eval("$if2(%album%,$upper(%title%))"), "ONE TWO");
        assert_eq!(eval("$caps(%title%)"), "One Two");
        assert_eq!(eval("$swapprefix(%artist%)"), "Test Band, The");
        assert_eq!(eval("$num($add(%tracknumber%,4),3)"), "007");
        assert_eq!(eval("$substr(%title%,1,3)|$right(%title%,3)"), "one|two");
        assert_eq!(eval("$ifgreater(%length_seconds%,100,long,short)"), "long");
        assert_eq!(eval("$div(1,0)"), "0");
    }

    #[test]
    fn malformed_input_does_not_panic() {
        for p in ["$if(", "[%x", "'", "$", "$nope()", "%", ")]", "$sub(-9223372036854775808,1)", "$left(é,1)", "$pad(x,99999999999)"] {
            eval(p);
        }
        assert_eq!(eval("$nope(1)"), "[bad call: $nope]");
    }
}
