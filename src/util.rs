use std::cmp::Ordering;

/// Case-insensitive comparison that orders digit runs by value ("Track 2" < "Track 10").
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().flat_map(char::to_lowercase).peekable(), b.chars().flat_map(char::to_lowercase).peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                fn run(i: &mut std::iter::Peekable<impl Iterator<Item = char>>) -> String {
                    let mut s = String::new();
                    while let Some(c) = i.next_if(|c| c.is_ascii_digit()) {
                        s.push(c);
                    }
                    s.trim_start_matches('0').to_owned()
                }
                let (x, y) = (run(&mut a), run(&mut b));
                match x.len().cmp(&y.len()).then_with(|| x.cmp(&y)) {
                    Ordering::Equal => {}
                    o => return o,
                }
            }
            (Some(x), Some(y)) if x == y => {
                a.next();
                b.next();
            }
            (Some(x), Some(y)) => return x.cmp(&y),
        }
    }
}

#[derive(PartialEq, Eq)]
pub struct Natural(pub String);

impl Ord for Natural {
    fn cmp(&self, o: &Self) -> Ordering {
        natural_cmp(&self.0, &o.0)
    }
}

impl PartialOrd for Natural {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

#[test]
fn natural_order() {
    let mut v = ["track 10", "Track 2", "track 02b", "alpha"];
    v.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(v, ["alpha", "Track 2", "track 02b", "track 10"]);
}
