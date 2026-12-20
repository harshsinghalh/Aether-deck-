#![forbid(unsafe_code, unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Offline syntax gate. Include disabled platform modules and integration tests.
use proc_macro2::{Delimiter, Ident, TokenStream, TokenTree};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::ExitCode,
};
use syn::{
    Block, Expr, Signature, Stmt,
    ext::IdentExt,
    visit::{self, Visit},
};

#[derive(Default)]
struct Audit {
    findings: Vec<(usize, String)>,
    functions: usize,
}

impl Audit {
    fn flag(&mut self, id: &Ident, reason: &str) {
        self.findings
            .push((id.span().start().line, format!("{id}  {reason}")));
    }

    fn body(&mut self, sig: &Signature, block: &Block) {
        self.functions += 1;
        let meaningful = block.stmts.iter().any(|stmt| match stmt {
            Stmt::Expr(Expr::Tuple(tuple), _) => !tuple.elems.is_empty(),
            Stmt::Expr(Expr::Return(ret), _) => ret.expr.is_some(),
            Stmt::Expr(Expr::Block(inner), _) => !inner.block.stmts.is_empty(),
            _ => true,
        });
        if !meaningful {
            self.flag(&sig.ident, "empty function body")
        }
    }

    // A separate lexical policy covers task markers in standalone source lines.
    fn task_markers(&mut self, source: &str) {
        for (index, line) in source.lines().enumerate() {
            let trimmed = line.trim_start();
            if let Some(body) = trimmed
                .strip_prefix("//")
                .or_else(|| trimmed.strip_prefix("/*"))
                .or_else(|| trimmed.strip_prefix('*'))
            {
                let mut words = body
                    .split(|ch: char| !ch.is_ascii_alphanumeric())
                    .filter(|word| !word.is_empty());
                if words.next().is_some_and(|word| {
                    word.eq_ignore_ascii_case("todo") || word.eq_ignore_ascii_case("fixme")
                }) {
                    self.findings
                        .push((index + 1, "unresolved source marker".to_string()));
                }
            }
        }
    }

    fn invocation(&mut self, name: &Ident, bang: bool) {
        match (name.unraw().to_string().as_str(), bang) {
            ("todo" | "unimplemented" | "panic", true) => self.flag(name, "forbidden macro"),
            ("unwrap" | "expect" | "unwrap_err" | "expect_err", false) => {
                self.flag(name, "unchecked assertion")
            }
            _ => {}
        }
    }

    // syn does not expand macros. Inspect the token trees of invocations as well
    // so an assertion or logging wrapper cannot hide a nested prohibited operation.
    fn nested(&mut self, tokens: TokenStream) {
        let mut last = None;
        for token in tokens {
            match token {
                TokenTree::Ident(name) => {
                    last = Some(name);
                    continue;
                }
                TokenTree::Punct(ref mark) if mark.as_char() == '!' => {
                    if let Some(id) = &last {
                        self.invocation(id, true);
                    }
                }
                TokenTree::Group(group) => {
                    if group.delimiter() == Delimiter::Parenthesis
                        && let Some(id) = &last
                    {
                        self.invocation(id, false);
                    }
                    self.nested(group.stream());
                }
                _ => {}
            }
            last = None;
        }
    }
}

impl<'ast> Visit<'ast> for Audit {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.body(&item.sig, &item.block);
        visit::visit_item_fn(self, item);
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.body(&item.sig, &item.block);
        visit::visit_impl_item_fn(self, item);
    }
    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if let Some(block) = &item.default {
            self.body(&item.sig, block);
        }
        visit::visit_trait_item_fn(self, item);
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Some(seg) = mac.path.segments.last() {
            self.invocation(&seg.ident, true)
        }
        self.nested(mac.tokens.clone());
    }
    fn visit_expr_method_call(&mut self, e: &'ast syn::ExprMethodCall) {
        self.invocation(&e.method, false);
        visit::visit_expr_method_call(self, e);
    }
    fn visit_expr_call(&mut self, e: &'ast syn::ExprCall) {
        if let Expr::Path(path) = e.func.as_ref()
            && let Some(seg) = path.path.segments.last()
        {
            self.invocation(&seg.ident, false);
        }
        visit::visit_expr_call(self, e);
    }
}

fn collect(dir: &Path, paths: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let meta = entry.file_type()?;
        let path = entry.path();
        if meta.is_symlink() {
            return Err(io::Error::other(format!(
                "unexpected symlink at {}",
                path.display()
            )));
        }
        if meta.is_dir() {
            if !matches!(
                entry.file_name().to_str(),
                Some(".git" | "target" | ".gradle" | "build")
            ) {
                collect(&path, paths)?
            }
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            paths.push(path)
        }
    }
    Ok(())
}

fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let root = env::current_dir()?;
    if !root.join("crates/aether-proto/src/lib.rs").is_file() {
        return Err("run aether-qa from the workspace root".into());
    }
    let mut paths = Vec::new();
    collect(&root, &mut paths)?;
    paths.sort();
    let mut functions = 0;
    let mut findings = 0;
    for path in &paths {
        let source = fs::read_to_string(path)?;
        let ast = syn::parse_file(&source).map_err(|err| {
            format!(
                "{} syntax error on line {}  {err}",
                path.display(),
                err.span().start().line
            )
        })?;
        let mut audit = Audit::default();
        audit.visit_file(&ast);
        audit.task_markers(&source);
        functions += audit.functions;
        findings += audit.findings.len();
        for (line, message) in audit.findings {
            eprintln!("{}:{line}  {message}", path.strip_prefix(&root)?.display());
        }
    }
    println!(
        "Rust syntax audit  {} files, {functions} functions, {findings} findings",
        paths.len()
    );
    Ok(if findings == 0 && functions > 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_disabled_nested_and_empty_bodies() -> syn::Result<()> {
        let source = r#"
            #[cfg(windows)] fn f() { core::todo ! (); }
            impl Thing { fn g(&self) { assert!(get().unwrap ()); } }
            trait T { fn ok(); fn empty() {} }
            fn check(){ Option::expect (x,"why"); }
            fn unit(){ () }
            fn bypass(){ return; }
            fn nested(){ log!(other!(r#unimplemented ! {})); }
        "#;
        let mut audit = Audit::default();
        audit.visit_file(&syn::parse_file(source)?);
        audit.task_markers(concat!("   // TO", "DO: pending"));
        assert_eq!(audit.findings.len(), 8);
        Ok(())
    }
    #[test]
    fn skips_comments_literals_and_trait_signatures() -> syn::Result<()> {
        let mut audit = Audit::default();
        audit.visit_file(&syn::parse_file(
            r#"
            trait C {fn declaration();}
            fn real(){ let example="unwrap ()"; /* panic ! () */ println!("{example}"); }
        "#,
        )?);
        assert_eq!(audit.functions, 1);
        assert!(audit.findings.is_empty());
        Ok(())
    }
}
