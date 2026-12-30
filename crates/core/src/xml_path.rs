//! XML responses: indented for reading, and an XPath subset to pick parts
//! of them, in the response filter, extract rules and tests.
//!
//! Paths: `/a/b`, `//item`, `*`, `..`, `.`, `@id`, `@*`, `text()`, and the
//! predicates `[2]`, `[last()]`, `[@id]`, `[@id='7']`, `[name='Ann']`,
//! `[text()='x']`, `[contains(@id,'7')]`; `count(path)`. A prefixed name
//! (`soap:Body`) matches by its local name, so namespaces need no setup.

use roxmltree::{Document, Node, NodeType};

/// Why a path can't be applied.
#[derive(Debug, Clone, PartialEq)]
pub enum XmlError {
    Syntax(String),
    NotXml(String),
    NoMatch,
}

impl std::fmt::Display for XmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            XmlError::Syntax(why) => write!(f, "{why}"),
            XmlError::NotXml(why) => write!(f, "The response isn't valid XML: {why}"),
            XmlError::NoMatch => write!(f, "Nothing in the response matches."),
        }
    }
}

// ---- indenting ----

enum Token<'a> {
    Open(&'a str),
    Close(&'a str),
    /// A self-closing tag, comment, CDATA, declaration or instruction.
    Whole(&'a str),
    Text(&'a str),
}

fn tokens(text: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            let t = rest[..end].trim();
            if !t.is_empty() {
                out.push(Token::Text(t));
            }
            rest = &rest[end..];
            continue;
        }
        let close = |end: &str| rest.find(end).map_or(rest.len(), |i| i + end.len());
        let end = if rest.starts_with("<!--") {
            close("-->")
        } else if rest.starts_with("<![CDATA[") {
            close("]]>")
        } else if rest.starts_with("<?") {
            close("?>")
        } else {
            // A tag: a '>' inside a quoted attribute doesn't end it.
            let mut quote = None;
            rest.char_indices()
                .find(|&(_, c)| match quote {
                    Some(q) if c == q => {
                        quote = None;
                        false
                    }
                    Some(_) => false,
                    None if c == '"' || c == '\'' => {
                        quote = Some(c);
                        false
                    }
                    None => c == '>',
                })
                .map_or(rest.len(), |(i, _)| i + 1)
        };
        let tag = &rest[..end];
        out.push(if tag.starts_with("</") {
            Token::Close(tag)
        } else if tag.starts_with("<!") || tag.starts_with("<?") || tag.ends_with("/>") {
            Token::Whole(tag)
        } else {
            Token::Open(tag)
        });
        rest = &rest[end..];
    }
    out
}

/// `text` with one element per line, indented by depth; an element holding
/// only text stays on one line. `None` when it isn't XML.
pub fn pretty(text: &str) -> Option<String> {
    Document::parse(text).ok()?;
    Some(indent(text))
}

fn indent(text: &str) -> String {
    let tokens = tokens(text);
    let mut out = String::new();
    let mut depth = 0usize;
    let mut i = 0;
    let mut line = |depth: usize, s: &str| {
        out.push_str(&"  ".repeat(depth));
        out.push_str(s);
        out.push('\n');
    };
    while i < tokens.len() {
        match &tokens[i] {
            Token::Open(open) => match (tokens.get(i + 1), tokens.get(i + 2)) {
                (Some(Token::Text(t)), Some(Token::Close(close))) => {
                    line(depth, &format!("{open}{t}{close}"));
                    i += 2;
                }
                (Some(Token::Close(close)), _) => {
                    line(depth, &format!("{open}{close}"));
                    i += 1;
                }
                _ => {
                    line(depth, open);
                    depth += 1;
                }
            },
            Token::Close(close) => {
                depth = depth.saturating_sub(1);
                line(depth, close);
            }
            Token::Whole(s) | Token::Text(s) => line(depth, s),
        }
        i += 1;
    }
    out.truncate(out.trim_end().len());
    out
}

// ---- paths ----

#[derive(Debug, Clone, PartialEq)]
enum Test {
    Name(String),
    AnyElement,
    Attr(String),
    AnyAttr,
    Text,
    Node,
    Parent,
    Itself,
}

#[derive(Debug, Clone, PartialEq)]
enum Subject {
    Attr(String),
    Child(String),
    Text,
}

#[derive(Debug, Clone, PartialEq)]
enum Pred {
    Index(usize),
    Last,
    Has(Subject),
    Equals(Subject, String),
    Contains(Subject, String),
}

#[derive(Debug, Clone, PartialEq)]
struct Step {
    /// After `//`: from every node below, not just the children.
    deep: bool,
    test: Test,
    preds: Vec<Pred>,
}

struct Parser<'a> {
    s: &'a str,
    at: usize,
}

fn syntax<T>(why: impl Into<String>) -> Result<T, XmlError> {
    Err(XmlError::Syntax(why.into()))
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.s[self.at..]
    }
    fn skip_space(&mut self) {
        self.at += self.rest().len() - self.rest().trim_start().len();
    }
    fn eat(&mut self, token: &str) -> bool {
        self.skip_space();
        if self.rest().starts_with(token) {
            self.at += token.len();
            true
        } else {
            false
        }
    }
    fn name(&mut self) -> Option<String> {
        self.skip_space();
        let len = self
            .rest()
            .char_indices()
            .find(|&(_, c)| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')))
            .map_or(self.rest().len(), |(i, _)| i);
        (len > 0).then(|| {
            let name = self.rest()[..len].to_owned();
            self.at += len;
            // `soap:Body` matches `Body` in any namespace.
            name.rsplit(':').next().unwrap_or_default().to_owned()
        })
    }
    fn literal(&mut self) -> Result<String, XmlError> {
        self.skip_space();
        let Some(q) = self.rest().chars().next().filter(|c| *c == '\'' || *c == '"') else {
            return syntax(format!("Expected a quoted value at {}", self.at + 1));
        };
        let body = &self.rest()[1..];
        let Some(end) = body.find(q) else { return syntax("A quote isn't closed") };
        let value = body[..end].to_owned();
        self.at += end + 2;
        Ok(value)
    }
    fn subject(&mut self) -> Result<Subject, XmlError> {
        if self.eat("@") {
            return self.name().map(Subject::Attr).ok_or(()).or_else(|()| syntax("Expected a name after @"));
        }
        if self.eat("text()") || self.eat(".") {
            return Ok(Subject::Text);
        }
        match self.name() {
            Some(n) => Ok(Subject::Child(n)),
            None => syntax(format!("Expected a test at {}", self.at + 1)),
        }
    }
    fn pred(&mut self) -> Result<Pred, XmlError> {
        self.skip_space();
        let digits = self.rest().chars().take_while(char::is_ascii_digit).count();
        let pred = if digits > 0 {
            let n: usize = self.rest()[..digits].parse().unwrap_or(0);
            self.at += digits;
            if n == 0 {
                return syntax("Positions start at 1");
            }
            Pred::Index(n)
        } else if self.eat("last()") {
            Pred::Last
        } else if self.eat("contains(") {
            let subject = self.subject()?;
            if !self.eat(",") {
                return syntax("contains() takes two arguments");
            }
            let value = self.literal()?;
            if !self.eat(")") {
                return syntax("contains( isn't closed");
            }
            Pred::Contains(subject, value)
        } else {
            let subject = self.subject()?;
            if self.eat("=") { Pred::Equals(subject, self.literal()?) } else { Pred::Has(subject) }
        };
        if !self.eat("]") {
            return syntax(format!("Expected ] at {}", self.at + 1));
        }
        Ok(pred)
    }
    fn step(&mut self, deep: bool) -> Result<Step, XmlError> {
        let test = if self.eat("..") {
            Test::Parent
        } else if self.eat(".") {
            Test::Itself
        } else if self.eat("@*") {
            Test::AnyAttr
        } else if self.eat("@") {
            match self.name() {
                Some(n) => Test::Attr(n),
                None => return syntax("Expected a name after @"),
            }
        } else if self.eat("*") {
            Test::AnyElement
        } else if self.eat("text()") {
            Test::Text
        } else if self.eat("node()") {
            Test::Node
        } else {
            match self.name() {
                Some(n) => Test::Name(n),
                None if self.rest().trim().is_empty() => return syntax("The path ends after /"),
                None => return syntax(format!("Unexpected \"{}\"", self.rest().trim())),
            }
        };
        let mut preds = Vec::new();
        while self.eat("[") {
            preds.push(self.pred()?);
        }
        Ok(Step { deep, test, preds })
    }
}

enum Expr {
    Path(Vec<Step>),
    Count(Vec<Step>),
}

fn parse_path(p: &mut Parser) -> Result<Vec<Step>, XmlError> {
    let mut steps = Vec::new();
    let mut deep = p.eat("//");
    if !deep {
        p.eat("/");
    }
    loop {
        steps.push(p.step(deep)?);
        if p.eat("//") {
            deep = true;
        } else if p.eat("/") {
            deep = false;
        } else {
            break;
        }
    }
    Ok(steps)
}

fn parse(expr: &str) -> Result<Expr, XmlError> {
    let mut p = Parser { s: expr.trim(), at: 0 };
    let out = if p.eat("count(") {
        let steps = parse_path(&mut p)?;
        if !p.eat(")") {
            return syntax("count( isn't closed");
        }
        Expr::Count(steps)
    } else {
        Expr::Path(parse_path(&mut p)?)
    };
    p.skip_space();
    if !p.rest().is_empty() {
        return syntax(format!("Unexpected \"{}\"", p.rest()));
    }
    Ok(out)
}

#[derive(Clone, Copy, PartialEq)]
enum Item<'a, 'i> {
    Node(Node<'a, 'i>),
    Attr(Node<'a, 'i>, usize),
}

impl Item<'_, '_> {
    fn key(&self) -> (usize, usize) {
        match self {
            Item::Node(n) => (n.id().get_usize(), 0),
            Item::Attr(n, i) => (n.id().get_usize(), i + 1),
        }
    }
}

/// An element's text: all the text inside it, trimmed.
fn text_of(node: Node) -> String {
    let text: String = node.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect();
    text.trim().to_owned()
}

fn local_is(node: Node, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name
}

fn subject_values(node: Node, subject: &Subject) -> Vec<String> {
    match subject {
        Subject::Attr(a) => node.attributes().filter(|x| x.name() == a).map(|x| x.value().to_owned()).collect(),
        Subject::Child(c) => node.children().filter(|n| local_is(*n, c)).map(text_of).collect(),
        Subject::Text => vec![text_of(node)],
    }
}

fn keep(item: &Item, pred: &Pred) -> bool {
    let Item::Node(node) = item else { return false };
    match pred {
        Pred::Has(s) => !subject_values(*node, s).is_empty(),
        Pred::Equals(s, v) => subject_values(*node, s).iter().any(|x| x == v),
        Pred::Contains(s, v) => subject_values(*node, s).iter().any(|x| x.contains(v.as_str())),
        Pred::Index(_) | Pred::Last => true,
    }
}

fn candidates<'a, 'i>(node: Node<'a, 'i>, test: &Test) -> Vec<Item<'a, 'i>> {
    let children = || node.children();
    match test {
        Test::Name(n) => children().filter(|c| local_is(*c, n)).map(Item::Node).collect(),
        Test::AnyElement => children().filter(Node::is_element).map(Item::Node).collect(),
        Test::Text => children().filter(Node::is_text).map(Item::Node).collect(),
        Test::Node => children().filter(|c| c.is_element() || c.is_text()).map(Item::Node).collect(),
        Test::Attr(a) => {
            node.attributes().enumerate().filter(|(_, x)| x.name() == a).map(|(i, _)| Item::Attr(node, i)).collect()
        }
        Test::AnyAttr => (0..node.attributes().len()).map(|i| Item::Attr(node, i)).collect(),
        Test::Parent => node.parent().map(Item::Node).into_iter().collect(),
        Test::Itself => vec![Item::Node(node)],
    }
}

fn run<'a, 'i>(doc: &'a Document<'i>, steps: &[Step]) -> Vec<Item<'a, 'i>> {
    let mut context = vec![Item::Node(doc.root())];
    for step in steps {
        let mut next = Vec::new();
        for item in &context {
            let Item::Node(node) = item else { continue };
            let from: Vec<Node> = if step.deep {
                node.descendants().filter(|n| n.is_element() || n.node_type() == NodeType::Root).collect()
            } else {
                vec![*node]
            };
            for from in from {
                let mut list = candidates(from, &step.test);
                for pred in &step.preds {
                    list = match pred {
                        Pred::Index(n) => list.get(n - 1).copied().into_iter().collect(),
                        Pred::Last => list.last().copied().into_iter().collect(),
                        _ => list.into_iter().filter(|i| keep(i, pred)).collect(),
                    };
                }
                next.extend(list);
            }
        }
        next.sort_by_key(Item::key);
        next.dedup_by_key(|i| i.key());
        context = next;
    }
    context
}

/// What a path picked, as text: an element as its XML, indented; an
/// attribute or text as its value.
pub fn select(text: &str, expr: &str) -> Result<Vec<String>, XmlError> {
    let expr = parse(expr)?;
    let doc = Document::parse(text).map_err(|e| XmlError::NotXml(e.to_string()))?;
    let items = match &expr {
        Expr::Count(steps) => return Ok(vec![run(&doc, steps).len().to_string()]),
        Expr::Path(steps) => run(&doc, steps),
    };
    if items.is_empty() {
        return Err(XmlError::NoMatch);
    }
    Ok(items
        .iter()
        .map(|item| match item {
            Item::Attr(n, i) => n.attributes().nth(*i).map(|a| a.value().to_owned()).unwrap_or_default(),
            Item::Node(n) if n.is_text() => n.text().unwrap_or_default().to_owned(),
            Item::Node(n) if n.node_type() == NodeType::Root => indent(text),
            Item::Node(n) => indent(&text[n.range()]),
        })
        .collect())
}

/// The first thing a path picks, as a value: an element's text, an
/// attribute's value, or the count. For extract rules and tests.
pub fn value(text: &str, expr: &str) -> Result<String, XmlError> {
    let parsed = parse(expr)?;
    let doc = Document::parse(text).map_err(|e| XmlError::NotXml(e.to_string()))?;
    match &parsed {
        Expr::Count(steps) => Ok(run(&doc, steps).len().to_string()),
        Expr::Path(steps) => match run(&doc, steps).first() {
            Some(Item::Attr(n, i)) => Ok(n.attributes().nth(*i).map(|a| a.value().to_owned()).unwrap_or_default()),
            Some(Item::Node(n)) => Ok(text_of(*n)),
            None => Err(XmlError::NoMatch),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOAP: &str = r#"<?xml version="1.0"?><soap:Envelope xmlns:soap="http://schemas.xmlsoap.org/soap/envelope/"><soap:Body><m:Users xmlns:m="urn:x"><m:User id="1" role="admin"><m:Name>Ann</m:Name></m:User><m:User id="2"><m:Name>Bob</m:Name><!-- a > b --></m:User><m:User id="3"><m:Name>Cy</m:Name></m:User></m:Users></soap:Body></soap:Envelope>"#;

    #[test]
    fn indents_xml() {
        let out = pretty(r#"<a x="1>2"><b>hi</b><c/><d></d><e><f>1</f></e></a>"#).unwrap();
        assert_eq!(out, "<a x=\"1>2\">\n  <b>hi</b>\n  <c/>\n  <d></d>\n  <e>\n    <f>1</f>\n  </e>\n</a>");
        assert!(pretty("not xml").is_none());
        assert!(pretty(SOAP).unwrap().contains("\n        <m:Name>Ann</m:Name>\n"));
    }

    #[test]
    fn picks_with_xpath() {
        let s = |e: &str| select(SOAP, e);
        assert_eq!(s("//User/@id").unwrap(), ["1", "2", "3"]);
        assert_eq!(s("//m:User[2]/m:Name/text()").unwrap(), ["Bob"]);
        assert_eq!(s("//User[last()]/@id").unwrap(), ["3"]);
        assert_eq!(s("//User[@role='admin']/Name").unwrap(), ["<m:Name>Ann</m:Name>"]);
        assert_eq!(s("//User[Name='Cy']/@id").unwrap(), ["3"]);
        assert_eq!(s("//User[contains(Name,'o')]/@id").unwrap(), ["2"]);
        assert_eq!(s("//User[@role]/@*").unwrap(), ["1", "admin"]);
        assert_eq!(s("/Envelope/Body/Users/User[1]/Name/..").unwrap().len(), 1);
        assert_eq!(s("count(//User)").unwrap(), ["3"]);
        assert_eq!(s("//Name[1]").unwrap().len(), 3, "the first Name of each User");
        assert_eq!(s("//Nope"), Err(XmlError::NoMatch));
        assert!(matches!(s("//User["), Err(XmlError::Syntax(_))));
        assert!(matches!(select("{}", "//a"), Err(XmlError::NotXml(_))));
    }

    #[test]
    fn values_for_extracts() {
        assert_eq!(value(SOAP, "//User[1]").unwrap(), "Ann");
        assert_eq!(value(SOAP, "//User[2]/@id").unwrap(), "2");
        assert_eq!(value(SOAP, "count(//User[@id])").unwrap(), "3");
        assert_eq!(value(SOAP, "//Missing"), Err(XmlError::NoMatch));
    }
}
