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
            import_stack: Vec::new(),
            return_value: None,
        }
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
            Expr::Steal {
                library: _,
                language: _,
                command: _,
            } => Ok(Value::Null),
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
                    if line.is_empty() {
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

    pub fn is_truthy(v: &Value) -> bool {
        match v {
            Value::Null => false,
            Value::Boolean(b) => *b,
            Value::Number(n) => *n != 0.0,
            Value::String(s) => !s.is_empty(),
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
