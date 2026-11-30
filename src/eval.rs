use crate::expr::{BinOp, Expr, Value};
use crate::parser::Environment;
use std::collections::HashMap;
use std::path::PathBuf;

/// Interpreter-side foreign-library resolution is no longer the integration
/// point. The compiled binary routes `func(args)@lang` through
/// `press_foreign` (and `steal{}` through `press_steal`) in
/// `src/codegen.rs`. This module only keeps a small parse-time registry
/// shape so the AST still compiles; it is not used by the runtime.
#[derive(Debug, Clone, Default)]
pub struct ForeignRegistry {
    #[allow(dead_code)]
    pub libraries: Vec<(String, String)>,
}

pub struct Interp {
    pub env: Environment,
    #[allow(dead_code)]
    pub foreign: ForeignRegistry,
    /// Module scope built by `crate::resolve::build_scope`, shared with
    /// codegen so both resolve bare foreign calls identically.
    pub scope: crate::resolve::Scope,
    /// Stack of module paths currently being imported, for cycle detection.
    pub import_stack: Vec<String>,
    /// When set, the current function call should return this value immediately.
    pub return_value: Option<Value>,
}

impl Interp {
    pub fn new() -> Self {
        Interp {
            env: Environment {
                variables: HashMap::new(),
                functions: HashMap::new(),
            },
            foreign: ForeignRegistry::default(),
            scope: crate::resolve::Scope::default(),
            import_stack: Vec::new(),
            return_value: None,
        }
    }

    /// Install the module scope for bare-call resolution. Codegen runs the
    /// same `build_scope` + `resolve_call` logic as a rewrite pass.
    pub fn set_scope(&mut self, scope: crate::resolve::Scope) {
        self.scope = scope;
    }

    /// Resolve a bare call name through the shared scope. `None` means press
    /// (a def'd function); `Some` is the foreign target (stubbed to Null).
    fn resolve_foreign(&self, name: &str) -> Option<crate::resolve::Target> {
        if self.env.functions.contains_key(name) {
            return None;
        }
        let press: std::collections::BTreeSet<String> =
            self.env.functions.keys().cloned().collect();
        crate::resolve::resolve_call(name, &self.scope, &press).ok()?
    }

    pub fn eval(&mut self, ex: &Expr) -> Result<Value, String> {
        match ex {
            Expr::Number(n) => Ok(Value::Number(*n)),
            Expr::String(s) => Ok(Value::String(s.clone())),
            Expr::Boolean(b) => Ok(Value::Boolean(*b)),
            Expr::Null => Ok(Value::Null),
            Expr::Variable(n) => self
                .env
                .variables
                .get(n)
                .cloned()
                .ok_or_else(|| format!("Unknown: {}", n)),
            Expr::FunctionCall(n, args) => {
                if matches!(n.as_str(), "arr" | "len" | "get" | "set") {
                    return self.eval_array_builtin(n, args);
                }
                if let Some(f) = self.env.functions.get(n) {
                    if args.len() != f.params.len() {
                        return Err(format!(
                            "Expected {} args, got {}",
                            f.params.len(),
                            args.len()
                        ));
                    }
                    let f = f.clone();
                    let mut fi = Interp::new();
                    fi.import_stack = self.import_stack.clone();
                    for (p, a) in f.params.iter().zip(args.iter()) {
                        let v = fi.eval(a)?;
                        fi.env.variables.insert(p.clone(), v);
                    }
                    let result = fi.eval_box(&f.body)?;
                    if let Some(ret_val) = fi.return_value.take() {
                        Ok(ret_val)
                    } else {
                        Ok(result)
                    }
                } else if self.resolve_foreign(n).is_some() {
                    // Bare call resolved through the shared module scope to a
                    // foreign target: same stub the explicit `f()@lang` path
                    // takes (the interpreter does not integrate libraries).
                    Ok(Value::Null)
                } else {
                    panic!("Not implemented: external")
                }
            }
            Expr::IfCond(c, tb, fb) => {
                let cv = self.eval(c)?;
                if cv == Value::Boolean(true) || cv == Value::Number(1.0) {
                    self.eval(tb)
                } else if let Some(fb) = fb {
                    self.eval(fb)
                } else {
                    Ok(Value::Null)
                }
            }
            Expr::Steal { .. } => Ok(Value::Null),
            Expr::Use { .. } => Ok(Value::Null),
            Expr::ForeignCall {
                function: _,
                args: _,
                language: _,
            } => Ok(Value::Null),
            Expr::Loop { condition, body } => {
                loop {
                    let cond_val = self.eval(condition)?;
                    if !Self::is_truthy(&cond_val) {
                        break;
                    }
                    self.eval(body)?;
                }
                Ok(Value::Null)
            }
            Expr::Let { bindings, body } => {
                let mut saved = Vec::new();
                for b in bindings {
                    let existing = self.env.variables.insert(b.name.clone(), Value::Null);
                    saved.push((b.name.clone(), existing));
                }
                for b in bindings.iter() {
                    let v = if let Some(expr) = &b.default {
                        self.eval(expr)?
                    } else {
                        Value::Null
                    };
                    self.env.variables.insert(b.name.clone(), v);
                }
                let result = self.eval(body);
                for (name, previous) in saved {
                    match previous {
                        Some(prev) => {
                            self.env.variables.insert(name, prev);
                        }
                        None => {
                            self.env.variables.remove(&name);
                        }
                    }
                }
                result
            }
            Expr::FunctionDef(_, _, _) => {
                panic!("FunctionDef should be handled during def{{ parsing")
            }
            Expr::Neg(e) => {
                let v = self.eval(e)?;
                Ok(Value::Number(-to_f64(&v)))
            }
            Expr::Update { name, value } => {
                let v = self.eval(value)?;
                self.env.variables.insert(name.clone(), v.clone());
                Ok(v)
            }
            Expr::Print(e) => {
                let v = self.eval(e)?;
                println!("{:?}", v);
                Ok(Value::Null)
            }
            Expr::Block(block) => {
                let mut last = Value::Null;
                for expr in block {
                    last = self.eval(expr)?;
                }
                Ok(last)
            }
            Expr::BinaryOp { op, left, right } => {
                let lv = self.eval(left)?;
                let rv = self.eval(right)?;
                Ok(match op {
                    BinOp::Add => Value::Number(to_f64(&lv) + to_f64(&rv)),
                    BinOp::Sub => Value::Number(to_f64(&lv) - to_f64(&rv)),
                    BinOp::Mul => Value::Number(to_f64(&lv) * to_f64(&rv)),
                    BinOp::Div => Value::Number(to_f64(&lv) / to_f64(&rv)),
                    BinOp::Eq => Value::Boolean(to_f64(&lv) == to_f64(&rv)),
                    BinOp::Ne => Value::Boolean(to_f64(&lv) != to_f64(&rv)),
                    BinOp::Lt => Value::Boolean(to_f64(&lv) < to_f64(&rv)),
                    BinOp::Le => Value::Boolean(to_f64(&lv) <= to_f64(&rv)),
                    BinOp::Gt => Value::Boolean(to_f64(&lv) > to_f64(&rv)),
                    BinOp::Ge => Value::Boolean(to_f64(&lv) >= to_f64(&rv)),
                })
            }
            Expr::Import { module, .. } => {
                let module_path = resolve_module_path(module)?;
                let canonical = module_path
                    .canonicalize()
                    .unwrap_or(module_path.clone())
                    .to_string_lossy()
                    .to_string();
                if self.import_stack.contains(&canonical) {
                    return Err(format!(
                        "circular import detected: {} -> {}",
                        self.import_stack.join(" -> "),
                        canonical
                    ));
                }
                self.import_stack.push(canonical);
                let source = std::fs::read_to_string(&module_path)
                    .map_err(|e| format!("failed to read module '{}': {}", module, e))?;
                let mut imported_env = Environment {
                    variables: HashMap::new(),
                    functions: HashMap::new(),
                };
                // Parse all lines from the imported module
                let lines: Vec<&str> = source.lines().collect();
                for line in &lines {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    if line.starts_with("def ") {
                        crate::parser::parse_def(line, 0, &mut imported_env)
                            .map_err(|e| format!("parse error in imported def '{}': {}", module, e))?;
                    } else {
                        let (expr, end) = crate::parser::parse_expr(line, 0)
                            .map_err(|e| format!("parse error in imported '{}': {}", module, e))?;
                        if !line[end..].trim().is_empty() {
                            return Err(format!("trailing input in imported module '{}'", module));
                        }
                        // Evaluate top-level expressions in the imported env
                        let mut temp_interp = Interp {
                            env: imported_env,
                            foreign: ForeignRegistry::default(),
                            scope: self.scope.clone(),
                            import_stack: self.import_stack.clone(),
                            return_value: None,
                        };
                        temp_interp.eval(&expr)?;
                        imported_env = temp_interp.env;
                    }
                }
                // Merge imported functions into current env
                for (name, func) in imported_env.functions {
                    self.env.functions.entry(name).or_insert(func);
                }
                self.import_stack.pop();
                Ok(Value::Null)
            }
            Expr::Return(e) => {
                let v = self.eval(e)?;
                self.return_value = Some(v);
                Ok(Value::Null)
            }
        }
    }

    pub fn eval_box(&mut self, body: &Expr) -> Result<Value, String> {
        self.eval(body)
    }

    fn eval_array_builtin(&mut self, name: &str, args: &[Expr]) -> Result<Value, String> {
        match name {
            "arr" => {
                if args.len() != 1 {
                    return Err(format!("arr() takes 1 arg, got {}", args.len()));
                }
                let n = to_f64(&self.eval(&args[0])?) as i64;
                let n = n.max(0) as usize;
                Ok(Value::Array(std::rc::Rc::new(std::cell::RefCell::new(
                    vec![Value::Number(0.0); n],
                ))))
            }
            "len" => {
                if args.len() != 1 {
                    return Err(format!("len() takes 1 arg, got {}", args.len()));
                }
                match self.eval(&args[0])? {
                    Value::Array(a) => Ok(Value::Number(a.borrow().len() as f64)),
                    Value::String(s) => Ok(Value::Number(s.len() as f64)),
                    _ => Err("len() expects an array".to_string()),
                }
            }
            "get" => {
                if args.len() != 2 {
                    return Err(format!("get() takes 2 args, got {}", args.len()));
                }
                let arr = self.eval(&args[0])?;
                let idx = to_f64(&self.eval(&args[1])?) as i64;
                match arr {
                    Value::Array(a) => {
                        let a = a.borrow();
                        if idx < 0 || idx as usize >= a.len() {
                            Ok(Value::Null)
                        } else {
                            Ok(a[idx as usize].clone())
                        }
                    }
                    _ => Err("get() expects an array".to_string()),
                }
            }
            "set" => {
                if args.len() != 3 {
                    return Err(format!("set() takes 3 args, got {}", args.len()));
                }
                let arr = self.eval(&args[0])?;
                let idx = to_f64(&self.eval(&args[1])?) as i64;
                let val = self.eval(&args[2])?;
                match arr {
                    Value::Array(a) => {
                        let mut a = a.borrow_mut();
                        if idx < 0 || idx as usize >= a.len() {
                            return Err("set() index out of bounds".to_string());
                        }
                        a[idx as usize] = val.clone();
                        Ok(val)
                    }
                    _ => Err("set() expects an array".to_string()),
                }
            }
            _ => unreachable!(),
        }
    }

    pub fn is_truthy(v: &Value) -> bool {
        match v {
            Value::Null => false,
            Value::Boolean(b) => *b,
            Value::Number(n) => *n != 0.0,
            Value::String(s) => !s.is_empty(),
            Value::Array(a) => !a.borrow().is_empty(),
        }
    }
}

fn to_f64(v: &Value) -> f64 {
    match v {
        Value::Number(n) => *n,
        Value::Boolean(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Null => 0.0,
        Value::String(_) => 0.0,
        Value::Array(a) => a.borrow().len() as f64,
    }
}

impl Default for Interp {
    fn default() -> Self {
        Self::new()
    }
}

/// Resolve a module name to a file path relative to the project root.
/// `import( utils )` → `utils.pressl`
/// `import( std/math )` → `std/math.pressl`
fn resolve_module_path(module: &str) -> Result<PathBuf, String> {
    let project_root = std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let path = project_root.join(format!("{}.pressl", module));
    if !path.exists() {
        return Err(format!(
            "module '{}' not found at {}",
            module,
            path.display()
        ));
    }
    Ok(path)
}
