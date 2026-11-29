use crate::expr::{BinOp, Expr, Value};
use crate::parser::Environment;
use std::collections::HashMap;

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
}

impl Interp {
    pub fn new() -> Self {
        Interp {
            env: Environment {
                variables: HashMap::new(),
                functions: HashMap::new(),
            },
            foreign: ForeignRegistry::default(),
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
                    let mut fi = Interp::new();
                    for (p, a) in f.params.iter().zip(args.iter()) {
                        let v = fi.eval(a)?;
                        fi.env.variables.insert(p.clone(), v);
                    }
                    fi.eval_box(&f.body)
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
        Value::Boolean(b) => if *b { 1.0 } else { 0.0 },
        Value::Null => 0.0,
        Value::String(_) => 0.0,
    }
}

impl Default for Interp {
    fn default() -> Self {
        Self::new()
    }
}
