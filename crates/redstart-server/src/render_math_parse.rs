#[derive(Debug, Clone)]
pub enum MathNode {
    Text(String),
    Frac(Vec<MathNode>, Vec<MathNode>),
    Sqrt(Vec<MathNode>),
    Script {
        base: Box<MathNode>,
        sup: Option<Vec<MathNode>>,
        sub: Option<Vec<MathNode>>,
    },
    Row(Vec<MathNode>),
}

const MAX_MATH_DEPTH: usize = 16;

fn lookup_latex_symbol(cmd: &str) -> Option<&'static str> {
    match cmd {
        "alpha" => Some("α"),
        "beta" => Some("β"),
        "gamma" => Some("γ"),
        "delta" => Some("δ"),
        "epsilon" | "varepsilon" => Some("ε"),
        "zeta" => Some("ζ"),
        "eta" => Some("η"),
        "theta" | "vartheta" => Some("θ"),
        "iota" => Some("ι"),
        "kappa" => Some("κ"),
        "lambda" => Some("λ"),
        "mu" => Some("μ"),
        "nu" => Some("ν"),
        "xi" => Some("ξ"),
        "pi" => Some("π"),
        "rho" => Some("ρ"),
        "sigma" => Some("σ"),
        "tau" => Some("τ"),
        "upsilon" => Some("υ"),
        "phi" | "varphi" => Some("φ"),
        "chi" => Some("χ"),
        "psi" => Some("ψ"),
        "omega" => Some("ω"),
        "Gamma" => Some("Γ"),
        "Delta" => Some("Δ"),
        "Theta" => Some("Θ"),
        "Lambda" => Some("Λ"),
        "Xi" => Some("Ξ"),
        "Pi" => Some("Π"),
        "Sigma" => Some("Σ"),
        "Phi" => Some("Φ"),
        "Psi" => Some("Ψ"),
        "Omega" => Some("Ω"),
        "sum" => Some("∑"),
        "prod" => Some("∏"),
        "int" => Some("∫"),
        "oint" => Some("∮"),
        "infty" => Some("∞"),
        "partial" => Some("∂"),
        "nabla" => Some("∇"),
        "pm" => Some("±"),
        "mp" => Some("∓"),
        "times" => Some("×"),
        "cdot" => Some("·"),
        "div" => Some("÷"),
        "le" | "leq" => Some("≤"),
        "ge" | "geq" => Some("≥"),
        "ne" | "neq" => Some("≠"),
        "approx" => Some("≈"),
        "equiv" => Some("≡"),
        "sim" => Some("∼"),
        "propto" => Some("∝"),
        "to" | "rightarrow" => Some("→"),
        "leftarrow" => Some("←"),
        "leftrightarrow" => Some("↔"),
        "Rightarrow" | "implies" => Some("⇒"),
        "Leftarrow" => Some("⇐"),
        "Leftrightarrow" | "iff" => Some("⇔"),
        "mapsto" => Some("↦"),
        "in" => Some("∈"),
        "notin" => Some("∉"),
        "subset" => Some("⊂"),
        "subseteq" => Some("⊆"),
        "supset" => Some("⊃"),
        "supseteq" => Some("⊇"),
        "cup" => Some("∪"),
        "cap" => Some("∩"),
        "emptyset" | "varnothing" => Some("∅"),
        "forall" => Some("∀"),
        "exists" => Some("∃"),
        "neg" | "lnot" => Some("¬"),
        "land" | "wedge" => Some("∧"),
        "lor" | "vee" => Some("∨"),
        "dots" | "ldots" => Some("…"),
        "cdots" => Some("⋯"),
        "quad" => Some("  "),
        "qquad" => Some("    "),
        "," | ";" | ":" => Some(" "),
        "%" => Some("%"),
        "{" => Some("{"),
        "}" => Some("}"),
        "|" => Some("‖"),
        _ => None,
    }
}

fn is_padded_operator(cmd: &str) -> bool {
    matches!(
        cmd,
        "le" | "leq"
            | "ge"
            | "geq"
            | "ne"
            | "neq"
            | "approx"
            | "equiv"
            | "to"
            | "rightarrow"
            | "leftarrow"
            | "leftrightarrow"
            | "Rightarrow"
            | "implies"
            | "iff"
            | "in"
            | "notin"
            | "times"
            | "cdot"
            | "pm"
            | "cup"
            | "cap"
            | "subset"
            | "subseteq"
    )
}

fn map_blackboard(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'R' => 'ℝ',
            'N' => 'ℕ',
            'Z' => 'ℤ',
            'Q' => 'ℚ',
            'C' => 'ℂ',
            'P' => 'ℙ',
            'E' => '𝔼',
            other => other,
        })
        .collect()
}

const MAX_MATH_NODES: usize = 1_024;

struct MathParser<'a> {
    src: &'a str,
    pos: usize,
    node_count: usize,
}

impl<'a> MathParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            node_count: 0,
        }
    }

    fn bump_node(&mut self) -> bool {
        if self.node_count >= MAX_MATH_NODES {
            return false;
        }
        self.node_count += 1;
        true
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }

    fn parse_seq(&mut self, stop_brace: bool, depth: usize) -> Vec<MathNode> {
        if depth > MAX_MATH_DEPTH {
            if stop_brace {
                self.skip_balanced_braces();
            }
            return Vec::new();
        }
        let mut out: Vec<MathNode> = Vec::new();
        while let Some(ch) = self.peek() {
            if self.node_count >= MAX_MATH_NODES {
                break;
            }
            if ch == '}' {
                self.pos += 1;
                if stop_brace {
                    break;
                }
                continue;
            }
            if ch.is_whitespace() {
                self.skip_ws();
                continue;
            }
            let Some(atom) = self.parse_atom(depth) else {
                break;
            };
            let node = self.parse_scripts(atom, depth);
            if let (Some(MathNode::Text(prev)), MathNode::Text(next)) = (out.last_mut(), &node) {
                prev.push_str(next);
            } else {
                out.push(node);
            }
        }
        out
    }

    fn skip_balanced_braces(&mut self) {
        let mut nest = 1usize;
        while let Some(ch) = self.next_char() {
            if ch == '\\' {
                let _ = self.next_char();
            } else if ch == '{' {
                nest += 1;
            } else if ch == '}' {
                nest -= 1;
                if nest == 0 {
                    break;
                }
            }
        }
    }

    fn parse_group(&mut self, depth: usize) -> Vec<MathNode> {
        self.skip_ws();
        if self.peek() == Some('{') {
            self.pos += 1;
            self.parse_seq(true, depth + 1)
        } else if let Some(atom) = self.parse_atom(depth + 1) {
            vec![atom]
        } else {
            Vec::new()
        }
    }

    fn parse_plain_group(&mut self) -> String {
        self.skip_ws();
        if self.peek() != Some('{') {
            return self.next_char().map_or_else(String::new, |c| c.to_string());
        }
        self.pos += 1;
        let mut depth = 1usize;
        let mut out = String::new();
        while self.pos < self.src.len() && depth > 0 {
            let Some(ch) = self.next_char() else { break };
            if ch == '\\'
                && let Some(esc) = self.next_char()
            {
                if matches!(esc, '{' | '}' | '\\') {
                    out.push(esc);
                } else {
                    out.push('\\');
                    out.push(esc);
                }
                continue;
            }
            if ch == '{' {
                depth += 1;
                out.push(ch);
            } else if ch == '}' {
                depth -= 1;
                if depth > 0 {
                    out.push(ch);
                }
            } else {
                out.push(ch);
            }
        }
        out
    }

    fn parse_atom(&mut self, depth: usize) -> Option<MathNode> {
        if depth > MAX_MATH_DEPTH || !self.bump_node() {
            return None;
        }
        self.skip_ws();
        let ch = self.peek()?;
        if ch == '}' {
            return None;
        }
        if ch == '{' {
            self.pos += 1;
            return Some(MathNode::Row(self.parse_seq(true, depth + 1)));
        }
        if ch == '\\' {
            return Some(self.parse_command(depth));
        }
        self.pos += ch.len_utf8();
        let formatted = match ch {
            '-' => "−".to_owned(),
            '=' | '+' | '<' | '>' => format!("\u{00A0}{ch}\u{00A0}"),
            _ => ch.to_string(),
        };
        Some(MathNode::Text(formatted))
    }

    fn read_command_name(&mut self) -> Option<&'a str> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphabetic() {
                self.pos += 1;
            } else {
                break;
            }
        }
        (self.pos > start).then(|| &self.src[start..self.pos])
    }

    fn parse_command(&mut self, depth: usize) -> MathNode {
        if depth > MAX_MATH_DEPTH || self.node_count > MAX_MATH_NODES {
            self.pos = self.src.len();
            return MathNode::Text(String::new());
        }
        let mut modifier_steps = 0usize;
        loop {
            if self.peek() == Some('\\') {
                self.pos += 1;
            }
            let Some(first) = self.peek() else {
                return MathNode::Text(if modifier_steps > 0 {
                    String::new()
                } else {
                    "\\".to_owned()
                });
            };
            if !first.is_ascii_alphabetic() {
                self.pos += first.len_utf8();
                let s = first.to_string();
                return MathNode::Text(lookup_latex_symbol(&s).unwrap_or(&s).to_owned());
            }
            let cmd = self.read_command_name().unwrap_or("");
            if matches!(cmd, "left" | "right" | "big" | "Big" | "bigg" | "Bigg") {
                modifier_steps += 1;
                self.skip_ws();
                match self.peek() {
                    Some('.') => {
                        self.pos += 1;
                        return MathNode::Text(String::new());
                    }
                    Some('\\') if modifier_steps < MAX_MATH_DEPTH => continue,
                    Some('\\') | None => return MathNode::Text(String::new()),
                    Some(c) => {
                        self.pos += c.len_utf8();
                        return MathNode::Text(c.to_string());
                    }
                }
            }
            return self.dispatch_command(cmd, depth);
        }
    }

    fn dispatch_command(&mut self, cmd: &str, depth: usize) -> MathNode {
        match cmd {
            "frac" | "dfrac" | "tfrac" => {
                MathNode::Frac(self.parse_group(depth + 1), self.parse_group(depth + 1))
            }
            "sqrt" => {
                self.skip_ws();
                if self.peek() == Some('[') {
                    while let Some(c) = self.next_char() {
                        if c == ']' {
                            break;
                        }
                    }
                }
                MathNode::Sqrt(self.parse_group(depth + 1))
            }
            "text" | "mathrm" | "mathbf" | "operatorname" | "mathit" => {
                MathNode::Text(self.parse_plain_group())
            }
            "mathbb" => MathNode::Text(map_blackboard(&self.parse_plain_group())),
            _ => lookup_latex_symbol(cmd).map_or_else(
                || MathNode::Text(cmd.to_owned()),
                |sym| {
                    MathNode::Text(if is_padded_operator(cmd) {
                        format!("\u{00A0}{sym}\u{00A0}")
                    } else {
                        sym.to_owned()
                    })
                },
            ),
        }
    }

    fn parse_scripts(&mut self, base: MathNode, depth: usize) -> MathNode {
        let mut sup: Option<Vec<MathNode>> = None;
        let mut sub: Option<Vec<MathNode>> = None;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('^') if sup.is_none() => {
                    self.pos += 1;
                    sup = Some(self.parse_group(depth + 1));
                }
                Some('_') if sub.is_none() => {
                    self.pos += 1;
                    sub = Some(self.parse_group(depth + 1));
                }
                _ => break,
            }
        }
        if sup.is_some() || sub.is_some() {
            MathNode::Script {
                base: Box::new(base),
                sup,
                sub,
            }
        } else {
            base
        }
    }
}

/// Parses a LaTeX math string into a structured [`MathNode`] sequence.
#[must_use]
pub fn parse_latex_nodes(src: &str) -> Vec<MathNode> {
    MathParser::new(src).parse_seq(false, 0)
}
