//! A WSDL 1.1 file turned into SOAP requests: one per operation, posted to
//! the service's address with its SOAPAction, the body a sample envelope
//! built from the schema in the file's types.

use std::collections::HashMap;

use roxmltree::{Document, Node};

use crate::import::collection;
use crate::model::{ApiRequest, Auth, AuthType, BodyDrafts, BodyType, Collection, HttpMethod, Kv};

const WSDL: &str = "http://schemas.xmlsoap.org/wsdl/";
const SOAP11: &str = "http://schemas.xmlsoap.org/wsdl/soap/";
const SOAP12: &str = "http://schemas.xmlsoap.org/wsdl/soap12/";
const XSD: &str = "http://www.w3.org/2001/XMLSchema";
const ENV11: &str = "http://schemas.xmlsoap.org/soap/envelope/";
const ENV12: &str = "http://www.w3.org/2003/05/soap-envelope";
/// Elements nested deeper than this are left out of a sample.
const MAX_DEPTH: usize = 12;

/// An XML document whose root is a WSDL `definitions` (or WSDL 2.0's
/// `description`).
pub fn looks_like(text: &str) -> bool {
    let head = text.trim_start();
    head.starts_with('<')
        && (head.contains("schemas.xmlsoap.org/wsdl") || head.contains("www.w3.org/ns/wsdl"))
        && (head.contains("definitions") || head.contains("description"))
}

pub fn parse(text: &str) -> Result<(crate::export::Export, Vec<String>), String> {
    let doc = Document::parse_with_options(text, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() })
        .map_err(|e| format!("This WSDL isn't well-formed XML: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().namespace() != Some(WSDL) || root.tag_name().name() != "definitions" {
        return Err("This is a WSDL 2.0 description, and Reqlo reads WSDL 1.1 (what nearly every SOAP service \
                    publishes)."
            .into());
    }
    let mut warnings = Vec::new();
    let schema = Schema::read(&doc);

    // message name → its parts: (name, element or type, is an element).
    let mut messages: HashMap<&str, Vec<(&str, &str, bool)>> = HashMap::new();
    for m in children(root, "message") {
        let parts = children(m, "part")
            .filter_map(|p| {
                let name = p.attribute("name").unwrap_or("");
                match (p.attribute("element"), p.attribute("type")) {
                    (Some(e), _) => Some((name, local(e), true)),
                    (None, Some(t)) => Some((name, local(t), false)),
                    _ => None,
                }
            })
            .collect();
        messages.insert(m.attribute("name").unwrap_or(""), parts);
    }
    // portType name → operation name → (input message, documentation).
    let mut port_types: HashMap<&str, HashMap<&str, (&str, String)>> = HashMap::new();
    for pt in children(root, "portType") {
        let ops = children(pt, "operation")
            .map(|op| {
                let input = children(op, "input").next().and_then(|i| i.attribute("message")).map(local).unwrap_or("");
                let docs = children(op, "documentation").next().and_then(|d| d.text()).unwrap_or("").trim().to_owned();
                (op.attribute("name").unwrap_or(""), (input, docs))
            })
            .collect();
        port_types.insert(pt.attribute("name").unwrap_or(""), ops);
    }
    // binding name → address, from the services' ports.
    let mut addresses: HashMap<&str, String> = HashMap::new();
    let mut service_name = "";
    for service in children(root, "service") {
        if service_name.is_empty() {
            service_name = service.attribute("name").unwrap_or("");
        }
        for port in children(service, "port") {
            let location = port
                .children()
                .find(|c| c.is_element() && c.tag_name().name() == "address")
                .and_then(|a| a.attribute("location"));
            if let (Some(b), Some(l)) = (port.attribute("binding"), location) {
                addresses.entry(local(b)).or_insert_with(|| l.to_owned());
            }
        }
    }

    // SOAP bindings, SOAP 1.1 first; 1.2 ones only for what 1.1 lacks.
    let mut bindings: Vec<(Node, bool)> = children(root, "binding")
        .filter_map(|b| {
            let soap = b.children().find(|c| c.is_element() && c.tag_name().name() == "binding")?;
            match soap.tag_name().namespace() {
                Some(SOAP11) => Some((b, false)),
                Some(SOAP12) => Some((b, true)),
                _ => None,
            }
        })
        .collect();
    bindings.sort_by_key(|(_, v12)| *v12);
    if bindings.is_empty() {
        return Err("This WSDL has no SOAP binding, so there is nothing to send.".into());
    }
    let mut requests = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (binding, v12) in bindings {
        let soap_ns = if v12 { SOAP12 } else { SOAP11 };
        let soap_of = |n, name| child_in(n, soap_ns, name);
        let default_style = soap_of(binding, "binding").and_then(|b| b.attribute("style")).unwrap_or("document");
        let binding_name = binding.attribute("name").unwrap_or("");
        let port_type = port_types.get(local(binding.attribute("type").unwrap_or(""))).cloned().unwrap_or_default();
        let url = addresses.get(binding_name).cloned().unwrap_or_default();
        if url.is_empty() {
            warnings.push(format!("The {binding_name} binding has no address; fill in its requests' URL."));
        }
        for op in children(binding, "operation") {
            let name = op.attribute("name").unwrap_or("");
            if !seen.insert(name.to_owned()) {
                continue;
            }
            let soap_op = soap_of(op, "operation");
            let action = soap_op.and_then(|o| o.attribute("soapAction")).unwrap_or("");
            let style = soap_op.and_then(|o| o.attribute("style")).unwrap_or(default_style);
            let input_body = children(op, "input").next().and_then(|i| soap_of(i, "body"));
            let rpc_ns = input_body.and_then(|b| b.attribute("namespace")).unwrap_or("");
            let (message, docs) = port_type.get(name).cloned().unwrap_or_default();
            let parts = messages.get(message).cloned().unwrap_or_default();
            let mut sample = Sample { schema: &schema, namespaces: Vec::new(), out: String::new() };
            if style == "rpc" {
                let ns = if rpc_ns.is_empty() { root.attribute("targetNamespace").unwrap_or("") } else { rpc_ns };
                let p = sample.prefix(ns);
                sample.line(2, &format!("<{p}:{name}>"));
                for (part, kind, is_element) in &parts {
                    if *is_element {
                        sample.global_element(kind, 3, &mut Vec::new());
                    } else {
                        sample.typed(part, None, kind, 3, &mut Vec::new());
                    }
                }
                sample.line(2, &format!("</{p}:{name}>"));
            } else {
                for (_, kind, is_element) in &parts {
                    if *is_element {
                        sample.global_element(kind, 2, &mut Vec::new());
                    }
                }
            }
            let body = sample.envelope(v12);
            let mut headers = vec![];
            if v12 {
                let mut ct = "application/soap+xml; charset=utf-8".to_owned();
                if !action.is_empty() {
                    ct.push_str(&format!("; action=\"{action}\""));
                }
                headers.push(Kv::new("Content-Type", ct));
            } else {
                headers.push(Kv::new("Content-Type", "text/xml; charset=utf-8"));
                headers.push(Kv::new("SOAPAction", format!("\"{action}\"")));
            }
            requests.push(ApiRequest {
                name: name.to_owned(),
                method: HttpMethod::Post,
                url: url.clone(),
                headers,
                body: body.clone(),
                body_type: BodyType::Xml,
                body_drafts: BodyDrafts { xml: body, ..BodyDrafts::default() },
                auth: Auth::of(AuthType::Inherit),
                docs,
                ..ApiRequest::default()
            });
        }
    }
    let id = crate::model::new_id();
    for (i, r) in requests.iter_mut().enumerate() {
        r.position = i as f64;
        r.collection_id = Some(id.clone());
    }
    let name = [service_name, root.attribute("name").unwrap_or(""), "SOAP service"]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or_default();
    let docs = children(root, "documentation").next().and_then(|d| d.text()).unwrap_or("").trim().to_owned();
    let c = Collection { id, name: name.to_owned(), docs, ..Collection::default() };
    Ok((collection(c, Vec::new(), requests), warnings))
}

/// The WSDL child elements of a node with this name.
fn children<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children()
        .filter(move |c| c.is_element() && c.tag_name().namespace() == Some(WSDL) && c.tag_name().name() == name)
}

/// A node's first child element in a namespace with this name.
fn child_in<'a, 'i>(n: Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.is_element() && c.tag_name().namespace() == Some(ns) && c.tag_name().name() == name)
}

fn local(qname: &str) -> &str {
    qname.rsplit(':').next().unwrap_or(qname)
}

/// The schemas in the WSDL's types, by name.
struct Schema<'a, 'i> {
    /// name → (declaration, its schema's namespace, children qualified)
    elements: HashMap<&'a str, (Node<'a, 'i>, &'a str, bool)>,
    complex: HashMap<&'a str, (Node<'a, 'i>, &'a str, bool)>,
    simple: HashMap<&'a str, Node<'a, 'i>>,
}

fn xs(n: &Node, name: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(XSD) && n.tag_name().name() == name
}

impl<'a, 'i> Schema<'a, 'i> {
    fn read(doc: &'a Document<'i>) -> Self {
        let mut s = Schema { elements: HashMap::new(), complex: HashMap::new(), simple: HashMap::new() };
        for schema in doc.descendants().filter(|n| xs(n, "schema")) {
            let ns = schema.attribute("targetNamespace").unwrap_or("");
            let qualified = schema.attribute("elementFormDefault") == Some("qualified");
            for c in schema.children().filter(Node::is_element) {
                let Some(name) = c.attribute("name") else { continue };
                if xs(&c, "element") {
                    s.elements.entry(name).or_insert((c, ns, qualified));
                } else if xs(&c, "complexType") {
                    s.complex.entry(name).or_insert((c, ns, qualified));
                } else if xs(&c, "simpleType") {
                    s.simple.entry(name).or_insert(c);
                }
            }
        }
        s
    }
}

/// A sample message being written, with the namespaces it uses.
struct Sample<'s, 'a, 'i> {
    schema: &'s Schema<'a, 'i>,
    namespaces: Vec<String>,
    out: String,
}

impl Sample<'_, '_, '_> {
    fn prefix(&mut self, ns: &str) -> String {
        let at = match self.namespaces.iter().position(|n| n == ns) {
            Some(at) => at,
            None => {
                self.namespaces.push(ns.to_owned());
                self.namespaces.len() - 1
            }
        };
        if at == 0 { "tns".into() } else { format!("ns{at}") }
    }

    fn line(&mut self, depth: usize, text: &str) {
        self.out.push_str(&"  ".repeat(depth));
        self.out.push_str(text);
        self.out.push('\n');
    }

    /// The element's tag: prefixed when it is in a namespace.
    fn tag(&mut self, name: &str, ns: Option<&str>) -> String {
        match ns {
            Some(ns) if !ns.is_empty() => format!("{}:{name}", self.prefix(ns)),
            _ => name.to_owned(),
        }
    }

    fn global_element(&mut self, name: &str, depth: usize, stack: &mut Vec<String>) {
        let Some(&(node, ns, _)) = self.schema.elements.get(name) else {
            self.line(depth, &format!("<{name}>?</{name}>"));
            return;
        };
        self.element(node, Some(ns), depth, stack);
    }

    /// An element declaration, with its content.
    fn element(&mut self, node: Node, ns: Option<&str>, depth: usize, stack: &mut Vec<String>) {
        if let Some(r) = node.attribute("ref") {
            return self.global_element(local(r), depth, stack);
        }
        let name = node.attribute("name").unwrap_or("item");
        if let Some(t) = node.attribute("type") {
            return self.typed(name, ns, local(t), depth, stack);
        }
        let tag = self.tag(name, ns);
        if let Some(ct) = node.children().find(|c| xs(c, "complexType")) {
            let ns_kids = self.child_ns(node);
            return self.complex(&tag, ct, ns_kids, depth, stack);
        }
        let value = node.children().find(|c| xs(c, "simpleType")).map(|s| self.simple_value(s)).unwrap_or("?".into());
        self.line(depth, &format!("<{tag}>{value}</{tag}>"));
    }

    /// The namespace children of a declaration get, when qualified.
    fn child_ns<'n>(&self, node: Node<'n, '_>) -> Option<&'n str> {
        let schema = node.ancestors().find(|n| xs(n, "schema"))?;
        (schema.attribute("elementFormDefault") == Some("qualified"))
            .then(|| schema.attribute("targetNamespace").unwrap_or(""))
    }

    fn typed(&mut self, name: &str, ns: Option<&str>, kind: &str, depth: usize, stack: &mut Vec<String>) {
        let tag = self.tag(name, ns);
        if let Some(&(ct, type_ns, qualified)) = self.schema.complex.get(kind) {
            if stack.iter().any(|s| s == kind) || depth > MAX_DEPTH {
                self.line(depth, &format!("<{tag}/>"));
                return;
            }
            stack.push(kind.to_owned());
            self.complex(&tag, ct, qualified.then_some(type_ns), depth, stack);
            stack.pop();
            return;
        }
        let value = match self.schema.simple.get(kind) {
            Some(&s) => self.simple_value(s),
            None => builtin(kind).into(),
        };
        self.line(depth, &format!("<{tag}>{value}</{tag}>"));
    }

    fn complex(&mut self, tag: &str, ct: Node, ns: Option<&str>, depth: usize, stack: &mut Vec<String>) {
        if let Some(sc) = ct.children().find(|c| xs(c, "simpleContent")) {
            let base = sc.descendants().find_map(|d| d.attribute("base")).map(local).unwrap_or("string");
            self.line(depth, &format!("<{tag}>{}</{tag}>", builtin(base)));
            return;
        }
        let start = self.out.len();
        self.line(depth, &format!("<{tag}>"));
        let inner = self.out.len();
        self.content(ct, ns, depth + 1, stack);
        if self.out.len() == inner {
            self.out.truncate(start);
            self.line(depth, &format!("<{tag}/>"));
        } else {
            self.line(depth, &format!("</{tag}>"));
        }
    }

    /// A complex type's particles, base type first.
    fn content(&mut self, node: Node, ns: Option<&str>, depth: usize, stack: &mut Vec<String>) {
        for c in node.children().filter(Node::is_element) {
            match c.tag_name().name() {
                "sequence" | "all" => self.content(c, ns, depth, stack),
                "choice" => {
                    if let Some(first) = c.children().find(Node::is_element) {
                        self.content_one(first, ns, depth, stack);
                    }
                }
                "complexContent" => self.content(c, ns, depth, stack),
                "extension" | "restriction" => {
                    if c.tag_name().name() == "extension"
                        && let Some(&(base, base_ns, q)) =
                            c.attribute("base").and_then(|b| self.schema.complex.get(local(b)))
                    {
                        self.content(base, q.then_some(base_ns), depth, stack);
                    }
                    self.content(c, ns, depth, stack);
                }
                "element" => self.content_one(c, ns, depth, stack),
                _ => {}
            }
        }
    }

    fn content_one(&mut self, node: Node, ns: Option<&str>, depth: usize, stack: &mut Vec<String>) {
        match node.tag_name().name() {
            "element" => {
                let own = match node.attribute("form") {
                    Some("qualified") => {
                        node.ancestors().find(|n| xs(n, "schema")).and_then(|s| s.attribute("targetNamespace"))
                    }
                    Some(_) => None,
                    None => ns,
                };
                self.element(node, own, depth, stack)
            }
            "sequence" | "all" => self.content(node, ns, depth, stack),
            "choice" => {
                if let Some(first) = node.children().find(Node::is_element) {
                    self.content_one(first, ns, depth, stack);
                }
            }
            _ => {}
        }
    }

    /// An enumeration's first value, or a value of the restricted type.
    fn simple_value(&self, simple: Node) -> String {
        let restriction = simple.children().find(|c| xs(c, "restriction"));
        if let Some(v) =
            restriction.and_then(|r| r.children().find(|c| xs(c, "enumeration"))).and_then(|e| e.attribute("value"))
        {
            return v.to_owned();
        }
        let base = restriction.and_then(|r| r.attribute("base")).map(local).unwrap_or("string");
        builtin(base).into()
    }

    fn envelope(self, v12: bool) -> String {
        let mut out = format!("<soapenv:Envelope xmlns:soapenv=\"{}\"", if v12 { ENV12 } else { ENV11 });
        for (i, ns) in self.namespaces.iter().enumerate() {
            let p = if i == 0 { "tns".into() } else { format!("ns{i}") };
            out.push_str(&format!(" xmlns:{p}=\"{ns}\""));
        }
        out.push_str(">\n  <soapenv:Header/>\n  <soapenv:Body>\n");
        out.push_str(&self.out);
        out.push_str("  </soapenv:Body>\n</soapenv:Envelope>\n");
        out
    }
}

/// A value of an XML Schema built-in type.
fn builtin(kind: &str) -> &'static str {
    match kind {
        "int" | "integer" | "long" | "short" | "byte" | "unsignedInt" | "unsignedLong" | "unsignedShort"
        | "unsignedByte" | "nonNegativeInteger" | "positiveInteger" => "0",
        "decimal" | "double" | "float" => "0.0",
        "boolean" => "false",
        "date" => "2026-01-01",
        "dateTime" => "2026-01-01T00:00:00Z",
        "time" => "00:00:00",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Export;

    const CALC: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<wsdl:definitions xmlns:wsdl="http://schemas.xmlsoap.org/wsdl/" xmlns:soap="http://schemas.xmlsoap.org/wsdl/soap/"
    xmlns:soap12="http://schemas.xmlsoap.org/wsdl/soap12/" xmlns:s="http://www.w3.org/2001/XMLSchema"
    xmlns:tns="http://tempuri.org/" targetNamespace="http://tempuri.org/">
  <wsdl:types>
    <s:schema elementFormDefault="qualified" targetNamespace="http://tempuri.org/">
      <s:element name="Add">
        <s:complexType><s:sequence>
          <s:element minOccurs="1" maxOccurs="1" name="intA" type="s:int"/>
          <s:element name="who" type="tns:Person"/>
          <s:element name="mode" type="tns:Mode"/>
        </s:sequence></s:complexType>
      </s:element>
      <s:complexType name="Person"><s:sequence>
        <s:element name="name" type="s:string"/>
        <s:element name="boss" type="tns:Person"/>
      </s:sequence></s:complexType>
      <s:simpleType name="Mode"><s:restriction base="s:string">
        <s:enumeration value="Fast"/><s:enumeration value="Slow"/>
      </s:restriction></s:simpleType>
      <s:element name="Ping"><s:complexType/></s:element>
    </s:schema>
  </wsdl:types>
  <wsdl:message name="AddSoapIn"><wsdl:part name="parameters" element="tns:Add"/></wsdl:message>
  <wsdl:message name="PingSoapIn"><wsdl:part name="parameters" element="tns:Ping"/></wsdl:message>
  <wsdl:portType name="CalcSoap">
    <wsdl:operation name="Add"><wsdl:documentation>Adds.</wsdl:documentation><wsdl:input message="tns:AddSoapIn"/></wsdl:operation>
    <wsdl:operation name="Ping"><wsdl:input message="tns:PingSoapIn"/></wsdl:operation>
  </wsdl:portType>
  <wsdl:binding name="CalcSoap12" type="tns:CalcSoap">
    <soap12:binding transport="http://schemas.xmlsoap.org/soap/http"/>
    <wsdl:operation name="Add"><soap12:operation soapAction="http://tempuri.org/Add"/>
      <wsdl:input><soap12:body use="literal"/></wsdl:input></wsdl:operation>
  </wsdl:binding>
  <wsdl:binding name="CalcSoap" type="tns:CalcSoap">
    <soap:binding transport="http://schemas.xmlsoap.org/soap/http"/>
    <wsdl:operation name="Add"><soap:operation soapAction="http://tempuri.org/Add" style="document"/>
      <wsdl:input><soap:body use="literal"/></wsdl:input></wsdl:operation>
    <wsdl:operation name="Ping"><soap:operation soapAction="http://tempuri.org/Ping"/>
      <wsdl:input><soap:body use="literal"/></wsdl:input></wsdl:operation>
  </wsdl:binding>
  <wsdl:service name="Calculator">
    <wsdl:port name="CalcSoap" binding="tns:CalcSoap"><soap:address location="http://127.0.0.1:8786/calc.asmx"/></wsdl:port>
    <wsdl:port name="CalcSoap12" binding="tns:CalcSoap12"><soap12:address location="http://127.0.0.1:8786/calc.asmx"/></wsdl:port>
  </wsdl:service>
</wsdl:definitions>"#;

    #[test]
    fn makes_a_request_per_operation() {
        assert!(looks_like(CALC));
        let (export, warnings) = parse(CALC).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let Export::Collection(c) = export else { panic!() };
        assert_eq!(c.collection.name, "Calculator");
        assert_eq!(c.requests.len(), 2);
        assert!(c.requests.iter().all(|r| r.collection_id.as_deref() == Some(c.collection.id.as_str())));
        let add = &c.requests[0];
        assert_eq!(
            (add.name.as_str(), add.method, add.url.as_str()),
            ("Add", HttpMethod::Post, "http://127.0.0.1:8786/calc.asmx")
        );
        assert_eq!(add.headers[1].value, "\"http://tempuri.org/Add\"");
        assert_eq!(add.docs, "Adds.");
        assert_eq!(
            add.body_drafts.xml,
            r#"<soapenv:Envelope xmlns:soapenv="http://schemas.xmlsoap.org/soap/envelope/" xmlns:tns="http://tempuri.org/">
  <soapenv:Header/>
  <soapenv:Body>
    <tns:Add>
      <tns:intA>0</tns:intA>
      <tns:who>
        <tns:name>?</tns:name>
        <tns:boss/>
      </tns:who>
      <tns:mode>Fast</tns:mode>
    </tns:Add>
  </soapenv:Body>
</soapenv:Envelope>
"#
        );
        assert!(c.requests[1].body_drafts.xml.contains("<tns:Ping/>"));
    }

    #[test]
    fn writes_rpc_calls_and_soap_12() {
        let rpc = r#"<definitions xmlns="http://schemas.xmlsoap.org/wsdl/" xmlns:soap12="http://schemas.xmlsoap.org/wsdl/soap12/"
            xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:tns="urn:hello" targetNamespace="urn:hello" name="Hello">
          <message name="SayIn"><part name="firstName" type="xsd:string"/><part name="age" type="xsd:int"/></message>
          <portType name="P"><operation name="say"><input message="tns:SayIn"/></operation></portType>
          <binding name="B" type="tns:P"><soap12:binding style="rpc"/>
            <operation name="say"><soap12:operation soapAction="urn:say"/><input><soap12:body namespace="urn:greet"/></input></operation>
          </binding>
          <service name="S"><port binding="tns:B"><soap12:address location="http://h/hello"/></port></service>
        </definitions>"#;
        let (Export::Collection(c), _) = parse(rpc).unwrap() else { panic!() };
        let say = &c.requests[0];
        assert_eq!(say.headers[0].value, "application/soap+xml; charset=utf-8; action=\"urn:say\"");
        let xml = &say.body_drafts.xml;
        assert!(
            xml.contains("xmlns:soapenv=\"http://www.w3.org/2003/05/soap-envelope\" xmlns:tns=\"urn:greet\""),
            "{xml}"
        );
        assert!(xml.contains("<tns:say>\n      <firstName>?</firstName>\n      <age>0</age>\n    </tns:say>"), "{xml}");
        assert!(parse("<description xmlns=\"http://www.w3.org/ns/wsdl\"/>").is_err());
    }
}
