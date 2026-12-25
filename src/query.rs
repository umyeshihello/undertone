//! Library queries: free words, or `field HAS|IS|GREATER|LESS|PRESENT|MISSING` with
//! AND / OR / NOT and parentheses.

use crate::track::Track;

#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    All,
    Words(Vec<String>),
    Has(String, String),
    Is(String, String),
    Greater(String, f64),
    Less(String, f64),
    Present(String),
    Not(Box<Query>),
    And(Box<Query>, Box<Query>),
    Or(Box<Query>, Box<Query>),
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    Quoted(String),
    Open,
    Close,
}

fn lex(s: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '(' => out.push(Tok::Open),
            ')' => out.push(Tok::Close),
            '"' => out.push(Tok::Quoted(it.by_ref().take_while(|c| *c != '"').collect())),
            // %album artist% lets a field name contain spaces.
            '%' => out.push(Tok::Word(it.by_ref().take_while(|c| *c != '%').collect())),
            c if c.is_whitespace() => {}
            c => {
                let mut w = String::from(c);
                while let Some(c) = it.next_if(|c| !c.is_whitespace() && !"()\"".contains(*c)) {
                    w.push(c);
                }
                out.push(Tok::Word(w));
            }
        }
    }
    out
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

const OPS: &[&str] = &["HAS", "IS", "GREATER", "LESS", "PRESENT", "MISSING"];

impl Parser {
    fn keyword(&self, at: usize) -> Option<&str> {
        match self.toks.get(at) {
            Some(Tok::Word(w)) => Some(w),
            _ => None,
        }
    }

    fn eat(&mut self, k: &str) -> bool {
        let hit = self.keyword(self.pos) == Some(k);
        self.pos += hit as usize;
        hit
    }

    fn or(&mut self) -> Option<Query> {
        let mut a = self.and()?;
        while self.eat("OR") {
            a = Query::Or(a.into(), self.and()?.into());
        }
        Some(a)
    }

    fn and(&mut self) -> Option<Query> {
        let mut a = self.unary()?;
        while self.eat("AND") {
            a = Query::And(a.into(), self.unary()?.into());
        }
        Some(a)
    }

    fn unary(&mut self) -> Option<Query> {
        if self.eat("NOT") {
            return Some(Query::Not(self.unary()?.into()));
        }
        if self.toks.get(self.pos) == Some(&Tok::Open) {
            self.pos += 1;
            let q = self.or()?;
            (self.toks.get(self.pos) == Some(&Tok::Close)).then_some(())?;
            self.pos += 1;
            return Some(q);
        }
        if let Some(op) = self.keyword(self.pos + 1).filter(|w| OPS.contains(w)) {
            let op = op.to_owned();
            let field = self.keyword(self.pos)?.to_uppercase();
            self.pos += 2;
            match op.as_str() {
                "PRESENT" => return Some(Query::Present(field)),
                "MISSING" => return Some(Query::Not(Query::Present(field).into())),
                _ => {}
            }
            let value = self.words()?.join(" ");
            return match op.as_str() {
                "HAS" => Some(Query::Has(field, value)),
                "IS" => Some(Query::Is(field, value)),
                "GREATER" => Some(Query::Greater(field, value.parse().ok()?)),
                _ => Some(Query::Less(field, value.parse().ok()?)),
            };
        }
        Some(Query::Words(self.words()?))
    }

    fn words(&mut self) -> Option<Vec<String>> {
        let mut out = Vec::new();
        while let Some(t) = self.toks.get(self.pos) {
            match t {
                Tok::Word(w) if w == "AND" || w == "OR" => break,
                Tok::Word(w) | Tok::Quoted(w) => out.push(w.to_lowercase()),
                _ => break,
            }
            self.pos += 1;
        }
        (!out.is_empty()).then_some(out)
    }
}

impl Query {
    /// Anything that is not a valid expression falls back to a plain word search, so results
    /// stay useful while an expression is still being typed.
    pub fn parse(text: &str) -> Query {
        if text.trim().is_empty() {
            return Query::All;
        }
        let mut p = Parser { toks: lex(text), pos: 0 };
        match p.or() {
            Some(q) if p.pos == p.toks.len() => q,
            _ => Query::Words(text.to_lowercase().split_whitespace().map(Into::into).collect()),
        }
    }

    pub fn matches(&self, t: &Track) -> bool {
        let field = |f: &str| {
            if f == "*" {
                Some(t.tags.values().flatten().cloned().collect::<Vec<_>>().join("\n"))
            } else {
                t.field(f)
            }
        };
        let number = |f: &str| {
            let v = field(f)?;
            let head: String =
                v.trim().chars().take_while(|c| c.is_ascii_digit() || ".-+".contains(*c)).collect();
            // Dates such as 1994-05-02 compare by year.
            head.parse::<f64>().ok().or_else(|| head.split('-').next()?.parse().ok())
        };
        match self {
            Query::All => true,
            Query::Words(words) => {
                let mut hay = t.tags.values().flatten().cloned().collect::<Vec<_>>().join("\n");
                hay.push('\n');
                hay.push_str(&t.field("FILENAME").unwrap_or_default());
                let hay = hay.to_lowercase();
                words.iter().all(|w| hay.contains(w))
            }
            Query::Has(f, v) => field(f).is_some_and(|x| x.to_lowercase().contains(v)),
            Query::Is(f, v) => field(f).is_some_and(|x| x.to_lowercase() == *v),
            Query::Greater(f, v) => number(f).is_some_and(|x| x > *v),
            Query::Less(f, v) => number(f).is_some_and(|x| x < *v),
            Query::Present(f) => field(f).is_some(),
            Query::Not(q) => !q.matches(t),
            Query::And(a, b) => a.matches(t) && b.matches(t),
            Query::Or(a, b) => a.matches(t) || b.matches(t),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(q: &str) -> bool {
        let mut t = Track { bitrate: 320, ..Default::default() };
        for (k, v) in [("ARTIST", "Quiet Harbour"), ("TITLE", "Low Tide"), ("DATE", "1994-05-02")] {
            t.tags.insert(k.into(), vec![v.into()]);
        }
        Query::parse(q).matches(&t)
    }

    #[test]
    fn queries() {
        assert!(hit("") && hit("harbour tide") && !hit("harbour storm"));
        assert!(hit("artist HAS quiet AND date GREATER 1990"));
        assert!(!hit("artist IS quiet") && hit("artist IS \"quiet harbour\""));
        assert!(hit("genre MISSING AND NOT title HAS storm"));
        assert!(hit("(title HAS storm OR bitrate GREATER 256) AND date LESS 1995"));
        assert!(hit("%album artist% HAS quiet"));
    }

    #[test]
    fn incomplete_expressions_fall_back_to_words() {
        assert_eq!(Query::parse("(artist HAS"), Query::Words(vec!["(artist".into(), "has".into()]));
        for q in ["AND", "NOT", "(", "a IS", "date GREATER x", "\"", "%"] {
            hit(q);
        }
    }
}
