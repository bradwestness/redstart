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

struct MathParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> MathParser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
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
            return Vec::new();
        }
        let mut out = Vec::new();
        while let Some(ch) = self.peek() {
            if stop_brace && ch == '}' {
                self.pos += 1;
                break;
            }
            if ch.is_whitespace() {
                self.skip_ws();
                continue;
            }
            let Some(atom) = self.parse_atom(depth) else {
                break;
            };
            out.push(self.parse_scripts(atom, depth));
        }
        out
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
        let start = self.pos;
        while self.pos < self.src.len() && depth > 0 {
            let Some(ch) = self.next_char() else { break };
            if ch == '{' {
                depth += 1;
            } else if ch == '}' {
                depth -= 1;
                if depth == 0 {
                    return self.src[start..self.pos - 1].to_owned();
                }
            }
        }
        self.src[start..self.pos].to_owned()
    }

    fn parse_atom(&mut self, depth: usize) -> Option<MathNode> {
        if depth > MAX_MATH_DEPTH {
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
            '=' | '+' | '<' | '>' => format!(" {ch} "),
            _ => ch.to_string(),
        };
        Some(MathNode::Text(formatted))
    }

    fn parse_command(&mut self, depth: usize) -> MathNode {
        self.pos += 1;
        let Some(first) = self.peek() else {
            return MathNode::Text("\\".to_owned());
        };
        if !first.is_ascii_alphabetic() {
            self.pos += first.len_utf8();
            let s = first.to_string();
            return MathNode::Text(lookup_latex_symbol(&s).unwrap_or(&s).to_owned());
        }
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphabetic() {
                self.pos += 1;
            } else {
                break;
            }
        }
        let cmd = &self.src[start..self.pos];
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
            "left" | "right" | "big" | "Big" | "bigg" | "Bigg" => {
                self.skip_ws();
                match self.peek() {
                    Some('.') => {
                        self.pos += 1;
                        MathNode::Text(String::new())
                    }
                    Some('\\') => self.parse_command(depth + 1),
                    Some(c) => {
                        self.pos += c.len_utf8();
                        MathNode::Text(c.to_string())
                    }
                    None => MathNode::Text(String::new()),
                }
            }
            _ => lookup_latex_symbol(cmd).map_or_else(
                || MathNode::Text(cmd.to_owned()),
                |sym| {
                    MathNode::Text(if is_padded_operator(cmd) {
                        format!(" {sym} ")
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
