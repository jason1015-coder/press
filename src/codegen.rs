use crate::expr::{BinOp, Expr};
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::{BasicMetadataTypeEnum, FloatType, IntType, PointerType, StructType};
use inkwell::values::FloatValue;
use inkwell::values::{
    BasicMetadataValueEnum, BasicValue, BasicValueEnum, FunctionValue, GlobalValue, IntValue,
    PointerValue, StructValue, ValueKind,
};
use inkwell::AddressSpace;
use inkwell::FloatPredicate;
use inkwell::IntPredicate;
use std::collections::HashMap;

/// Reference count sentinel for values that live in read-only memory and must
/// never be freed. `press_retain`/`press_release` treat this as a no-op.
const IMMORTAL_RC: u64 = i64::MAX as u64;

/// Split press source into statements: one expression each, joined across
/// newlines while parentheses are still open, with `#` comments removed.
///
/// A `def` or `let` body therefore reads naturally over several lines:
///
/// ```text
/// def frame(st)(
///   (
///     put(st, 0, 1),   # first step
///     put(st, 1, 2)
///   )
/// )
/// ```
pub fn press_statements(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut depth = 0i32;

    for raw in source.lines() {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        // Drop a trailing comment, but not a `#` inside a string literal.
        let mut cut = raw.len();
        let mut in_str = false;
        let mut escaped = false;
        for (idx, c) in raw.char_indices() {
            if in_str {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    in_str = false;
                }
                continue;
            }
            match c {
                '"' => in_str = true,
                '#' => {
                    cut = idx;
                    break;
                }
                _ => {}
            }
        }
        let line = raw[..cut].trim();
        if line.is_empty() {
            continue;
        }
        if !buf.is_empty() {
            buf.push(' ');
        }
        buf.push_str(line);

        in_str = false;
        escaped = false;
        for c in line.chars() {
            if in_str {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    in_str = false;
                }
                continue;
            }
            match c {
                '"' => in_str = true,
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
        }
        if depth <= 0 {
            depth = 0;
            out.push(std::mem::take(&mut buf));
        }
    }
    if !buf.trim().is_empty() {
        out.push(buf);
    }
    out
}

/// The runtime object header. Every press value is a pointer to one of these:
///
/// ```text
/// %obj = { i64 refcount, i32 tag, double num, i8* payload }
/// ```
///
/// `tag` is 0=null, 1=number, 2=string, 3=bool. `payload` carries the string
/// bytes for tag 2 and is null otherwise. The refcount is `IMMORTAL_RC` for
/// literals emitted into read-only memory, so retain/release on them are no-ops.
pub struct Codegen<'ctx> {
    ctx: &'ctx Context,
    module: Module<'ctx>,
    builder: Builder<'ctx>,
    i32: IntType<'ctx>,
    i64: IntType<'ctx>,
    i8: IntType<'ctx>,
    i8_ptr: PointerType<'ctx>,
    f64: FloatType<'ctx>,
    i1: IntType<'ctx>,
    /// The heap object layout `{ i64, i32, double, i8* }`.
    val_type: StructType<'ctx>,
    printf: FunctionValue<'ctx>,
    malloc: FunctionValue<'ctx>,
    free: FunctionValue<'ctx>,
    press_alloc: FunctionValue<'ctx>,
    press_retain: FunctionValue<'ctx>,
    press_release: FunctionValue<'ctx>,
    press_print: FunctionValue<'ctx>,
    press_truthy: FunctionValue<'ctx>,
    press_steal: FunctionValue<'ctx>,
    press_foreign: FunctionValue<'ctx>,
    press_println: FunctionValue<'ctx>,
    strings: HashMap<String, GlobalValue<'ctx>>,
    /// Immortal literal objects (numbers, bools, null, strings) keyed by a
    /// stable description, emitted once as read-only globals.
    immortal: HashMap<String, GlobalValue<'ctx>>,
    functions: HashMap<String, FunctionValue<'ctx>>,
    named_values: HashMap<String, BasicValueEnum<'ctx>>,
    /// Stack of module paths currently being imported, for cycle detection.
    import_stack: Vec<String>,
}

impl<'ctx> Codegen<'ctx> {
    pub fn new(ctx: &'ctx Context) -> Self {
        let module = ctx.create_module("press");
        let builder = ctx.create_builder();
        let i32 = ctx.i32_type();
        let i64 = ctx.i64_type();
        let i8 = ctx.i8_type();
        let i8_ptr = ctx.ptr_type(AddressSpace::default());
        let f64 = ctx.f64_type();
        let void = ctx.void_type();
        let i1 = ctx.bool_type();
        let val_type = ctx.struct_type(&[i64.into(), i32.into(), f64.into(), i8_ptr.into()], false);

        let printf_ty = i32.fn_type(&[i8_ptr.into()], true);
        let printf = module.add_function("printf", printf_ty, None);

        // libc allocator. `size_t` is a machine word; i64 matches on the targets
        // this backend supports.
        let malloc_ty = i8_ptr.fn_type(&[i64.into()], false);
        let malloc = module.add_function("malloc", malloc_ty, None);
        let free_ty = void.fn_type(&[i8_ptr.into()], false);
        let free = module.add_function("free", free_ty, None);

        // ARC runtime. Every value is an `i8*` to an `%obj`.
        let pa_ty = i8_ptr.fn_type(&[i64.into(), i32.into(), f64.into(), i8_ptr.into()], false);
        let press_alloc = module.add_function("press_alloc", pa_ty, None);
        let pr_ty = i8_ptr.fn_type(&[i8_ptr.into()], false);
        let press_retain = module.add_function("press_retain", pr_ty, None);
        let prel_ty = void.fn_type(&[i8_ptr.into()], false);
        let press_release = module.add_function("press_release", prel_ty, None);

        let pp_ty = void.fn_type(&[i8_ptr.into()], false);
        let press_print = module.add_function("press_print", pp_ty, None);

        let pt_ty = i1.fn_type(&[i8_ptr.into()], false);
        let press_truthy = module.add_function("press_truthy", pt_ty, None);

        let ps_ty = i8_ptr.fn_type(
            &[i8_ptr.into(), i8_ptr.into(), i8_ptr.into(), i64.into()],
            false,
        );
        let press_steal = module.add_function("press_steal", ps_ty, None);

        // `press_foreign(name, language, receiver, args, argc)` is defined by the
        // C runtime `rho build` links next to the generated assembly; it owns the
        // foreign-call bridge (for `@python`, embedded CPython when `rho build`
        // could link libpython, otherwise an external interpreter).
        let pf_ty = i8_ptr.fn_type(
            &[
                i8_ptr.into(),
                i8_ptr.into(),
                i8_ptr.into(),
                i8_ptr.into(),
                i64.into(),
            ],
            false,
        );
        let press_foreign = module.add_function("press_foreign", pf_ty, None);

        let ppl_ty = void.fn_type(&[i8_ptr.into()], false);
        let press_println = module.add_function("press_println", ppl_ty, None);

        let mut cg = Codegen {
            ctx,
            module,
            builder,
            i32,
            i64,
            i8,
            i8_ptr,
            f64,
            i1,
            val_type,
            printf,
            malloc,
            free,
            press_alloc,
            press_retain,
            press_release,
            press_print,
            press_truthy,
            press_steal,
            press_foreign,
            press_println,
            strings: HashMap::new(),
            immortal: HashMap::new(),
            functions: HashMap::new(),
            named_values: HashMap::new(),
            import_stack: Vec::new(),
        };
        cg.build_press_alloc_body();
        cg.build_press_retain_body();
        cg.build_press_release_body();
        cg.build_press_print_body();
        cg.build_press_truthy_body();
        cg.build_press_steal_body();
        cg.build_press_println_body();
        cg
    }

    pub fn module(&self) -> &Module<'ctx> {
        &self.module
    }

    pub fn compile_entry(&mut self, source: &str) -> Result<(), String> {
        let statements = press_statements(source);
        let mut body_lines: Vec<Expr> = Vec::new();
        let mut fn_defs: Vec<(String, Vec<String>, Expr)> = Vec::new();
        for line in &statements {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with("def ") {
                let mut env = crate::parser::Environment {
                    variables: HashMap::new(),
                    functions: HashMap::new(),
                };
                // `parse_def` expects the input to start with `def ` itself, so
                // pass the whole line rather than a pre-stripped slice.
                let (expr, _) = crate::parser::parse_def(line, 0, &mut env)
                    .map_err(|e| format!("parse error in `{}`: {}", line.chars().take(60).collect::<String>(), e))?;
                if let Expr::FunctionDef(name, params, body) = expr {
                    fn_defs.push((name, params, *body));
                } else {
                    return Err("expected FunctionDef".into());
                }
            } else {
                let (expr, end) = crate::parser::parse_expr(line, 0)
                    .map_err(|e| format!("parse error: {}", e))?;
                if !line[end..].trim().is_empty() {
                    return Err(format!(
                        "trailing input after `{}`",
                        line.chars().take(60).collect::<String>()
                    ));
                }
                body_lines.push(expr);
            }
        }
        for (name, params, _) in &fn_defs {
            self.declare_function(name, params)?;
        }
        // Declare the entry point `main` (returns i32 exit code). It is declared
        // here so that user functions can reference it and so the top-level body
        // always has a function to be compiled into.
        if self.functions.get("main").is_none() {
            let ft = self.i32.clone().fn_type(&[], false);
            let fv = self.module.add_function("main", ft, None);
            self.functions.insert("main".to_string(), fv);
        }
        let main = self.functions.get("main").unwrap().clone();
        let main_entry = self.ctx.append_basic_block(main.clone(), "entry");
        self.builder.position_at_end(main_entry);
        // Function bodies are emitted serially: inkwell's `Context`/`Module` are
        // not `Sync`, so per-function codegen cannot share them across threads.
        // The parallelism win is taken in `rho` (sandbox installs) and in def
        // parsing; codegen itself stays single-threaded and deterministic.
        for (name, params, body) in &fn_defs {
            self.compile_function_body(name, params, body)?;
        }
        // compile_function_body leaves the builder positioned inside the last
        // user function, so return to `main`'s entry block for the top-level body.
        self.builder.position_at_end(main_entry);
        if !body_lines.is_empty() {
            let mut last = None;
            let mut last_was_print = false;
            for (i, expr) in body_lines.iter().enumerate() {
                if matches!(expr, Expr::Print(_)) {
                    last_was_print = true;
                } else {
                    last_was_print = false;
                }
                let v = self.compile_expr(expr)?;
                // Every top-level expression yields an owned reference. All but
                // the last are statement temporaries and are released here.
                if i + 1 != body_lines.len() {
                    self.call_release(&v);
                }
                last = Some(v);
            }
            let last = last.unwrap();
            if !last_was_print {
                self.call_press_print(&last);
            }
            // The final value is consumed by the print above (or is the immortal
            // null produced by a trailing `print`), so release our reference.
            self.call_release(&last);
        }
        let mainexit = self.ctx.append_basic_block(main.clone(), "mainexit");
        // Terminate the current block (either `main`'s entry, or the exit block
        // left behind by the last top-level expression) by branching to `mainexit`.
        self.builder.build_unconditional_branch(mainexit).unwrap();
        self.builder.position_at_end(mainexit);
        self.builder
            .build_return(Some(&self.i32.const_int(0, false).as_basic_value_enum()))
            .ok();
        Ok(())
    }

    fn declare_function(
        &mut self,
        name: &str,
        params: &[String],
    ) -> Result<FunctionValue<'ctx>, String> {
        if let Some(fv) = self.functions.get(name) {
            if fv.count_basic_blocks() > 0 {
                return Err(format!("duplicate definition of function `{}`", name));
            }
            return Ok(fv.clone());
        }
        // ABI: every parameter and the return value is an `i8*` to an `%obj`.
        let pt_meta: Vec<BasicMetadataTypeEnum<'ctx>> =
            params.iter().map(|_| self.i8_ptr.clone().into()).collect();
        let ft = self.i8_ptr.clone().fn_type(&pt_meta, false);
        let fv = self.module.add_function(name, ft, None);
        self.functions.insert(name.to_string(), fv.clone());
        Ok(fv)
    }

    fn compile_function_body(
        &mut self,
        name: &str,
        params: &[String],
        body: &Expr,
    ) -> Result<(), String> {
        let fv = self.functions.get(name).unwrap();
        let entry = self.ctx.append_basic_block(fv.clone(), "entry");
        self.builder.position_at_end(entry);
        let mut saved: Vec<(String, Option<BasicValueEnum<'ctx>>)> = Vec::new();
        // Parameters take ownership of the caller's argument references; the
        // caller does not release them after the call.
        let mut bound: Vec<BasicValueEnum<'ctx>> = Vec::new();
        let n = fv.count_params() as usize;
        for i in 0..n {
            let pval = match fv.get_nth_param(i as u32) {
                Some(v) => v,
                None => return Err(format!("missing param {}", i)),
            };
            let pname = &params[i];
            let prev = self.named_values.insert(pname.clone(), pval);
            saved.push((pname.clone(), prev));
            bound.push(pval);
        }
        let body_val = self.compile_expr(body)?;
        // The caller owns the returned value, so it needs a reference of its own
        // before the parameter references are dropped. Otherwise a body that
        // simply returns a parameter would hand back a freed object.
        let returned = self.call_retain(&body_val);
        for p in &bound {
            self.call_release(p);
        }
        self.builder
            .build_return(Some(&returned))
            .map_err(|e| format!("return: {}", e))?;
        for (pname, prev) in saved {
            match prev {
                Some(p) => {
                    self.named_values.insert(pname, p);
                }
                None => {
                    self.named_values.remove(&pname);
                }
            }
        }
        Ok(())
    }

    fn compile_expr(&mut self, expr: &Expr) -> Result<BasicValueEnum<'ctx>, String> {
        match expr {
            Expr::Number(n) => Ok(self.number_box(*n)),
            Expr::String(s) => Ok(self.string_box(s)),
            Expr::Boolean(b) => Ok(self.bool_box(*b)),
            Expr::Null => Ok(self.null_box()),
            Expr::Variable(name) => {
                // A read yields a new owned reference; the binding keeps its own.
                let v = self
                    .named_values
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("unknown variable: {}", name))?;
                Ok(self.call_retain(&v))
            }
            Expr::Let { bindings, body } => {
                let mut saved: Vec<(String, Option<BasicValueEnum<'ctx>>)> = Vec::new();
                for b in bindings {
                    let placeholder = self.null_box();
                    let prev = self.named_values.insert(b.name.clone(), placeholder);
                    saved.push((b.name.clone(), prev));
                }
                let mut bound: Vec<BasicValueEnum<'ctx>> = Vec::new();
                for b in bindings.iter() {
                    let v = match &b.default {
                        Some(d) => self.compile_expr(d)?,
                        None => self.null_box(),
                    };
                    self.named_values.insert(b.name.clone(), v.clone());
                    bound.push(v);
                }
                let result = self.compile_expr(body)?;
                // Scope exit: release the bindings' references, then restore any
                // outer bindings we shadowed (those belong to the outer scope).
                for v in &bound {
                    self.call_release(v);
                }
                for (name, prev) in saved {
                    match prev {
                        Some(p) => {
                            self.named_values.insert(name, p);
                        }
                        None => {
                            self.named_values.remove(&name);
                        }
                    }
                }
                Ok(result)
            }
            Expr::IfCond(cond, then_b, else_b) => {
                let cond_val = self.compile_expr(cond)?;
                let c = self.call_truthy(&cond_val);
                self.call_release(&cond_val);
                let func = self
                    .builder
                    .get_insert_block()
                    .unwrap()
                    .get_parent()
                    .unwrap();
                let then_blk = self.ctx.append_basic_block(func.clone(), "then");
                let else_blk = self.ctx.append_basic_block(func.clone(), "else");
                let merge = self.ctx.append_basic_block(func.clone(), "ifmerge");
                self.builder
                    .build_conditional_branch(c, then_blk, else_blk)
                    .map_err(|e| e.to_string())?;
                self.builder.position_at_end(then_blk);
                let then_val = self.compile_expr(then_b)?;
                // A branch body can itself contain `if`/`loop` expressions, which
                // open and merge their own blocks, so the block that falls
                // through into `merge` is wherever the builder ended up rather
                // than the block we started the branch in. The phi must name
                // those actual predecessors or the IR fails verification.
                let then_end = self
                    .builder
                    .get_insert_block()
                    .ok_or("no insert block after then branch")?;
                self.builder
                    .build_unconditional_branch(merge)
                    .map_err(|e| e.to_string())?;
                self.builder.position_at_end(else_blk);
                // A missing `else` still gets its own block so the null result is
                // materialized there instead of after the then-branch terminator.
                let ev = match else_b.as_ref() {
                    Some(fb) => self.compile_expr(fb)?,
                    None => self.null_box(),
                };
                let else_end = self
                    .builder
                    .get_insert_block()
                    .ok_or("no insert block after else branch")?;
                self.builder
                    .build_unconditional_branch(merge)
                    .map_err(|e| e.to_string())?;
                self.builder.position_at_end(merge);
                // Only the taken branch's value is created at runtime; it flows
                // through the phi to the caller, which releases the result.
                let phi = self
                    .builder
                    .build_phi(self.i8_ptr.clone(), "ifphi")
                    .map_err(|e| e.to_string())?;
                phi.add_incoming(&[(&then_val, then_end), (&ev, else_end)]);
                Ok(phi.as_basic_value())
            }
            Expr::Loop { condition, body } => {
                let func = self
                    .builder
                    .get_insert_block()
                    .unwrap()
                    .get_parent()
                    .unwrap();
                let header = self.ctx.append_basic_block(func.clone(), "loopheader");
                let body_blk = self.ctx.append_basic_block(func.clone(), "loopbody");
                let exit = self.ctx.append_basic_block(func.clone(), "loopexit");
                // Branch from the current block into the loop header so that the
                // current block (e.g. `main`'s entry) stays terminated.
                self.builder
                    .build_unconditional_branch(header)
                    .map_err(|e| e.to_string())?;
                self.builder.position_at_end(header);
                let cond_val = self.compile_expr(condition)?;
                let c = self.call_truthy(&cond_val);
                self.call_release(&cond_val);
                self.builder
                    .build_conditional_branch(c, body_blk, exit)
                    .map_err(|e| e.to_string())?;
                self.builder.position_at_end(body_blk);
                let body_val = self.compile_expr(body)?;
                // The body value is discarded each iteration.
                self.call_release(&body_val);
                self.builder
                    .build_unconditional_branch(header)
                    .map_err(|e| e.to_string())?;
                self.builder.position_at_end(exit);
                Ok(self.null_box())
            }
            Expr::FunctionDef(_, _, _) => Err("FunctionDef handled at top level".into()),
            Expr::Neg(e) => {
                let v = self.compile_expr(e)?;
                let num = self.load_num(&v);
                let neg = self.builder.build_float_neg(num, "neg").unwrap();
                self.call_release(&v);
                Ok(self.make_number(neg))
            }
            Expr::Update { name, value } => {
                let v = self.compile_expr(value)?;
                // Rebinding drops the previous binding's reference.
                if let Some(prev) = self.named_values.get(name).cloned() {
                    self.call_release(&prev);
                }
                self.named_values.insert(name.clone(), v.clone());
                // The caller receives its own reference to the stored value.
                Ok(self.call_retain(&v))
            }
            Expr::Print(e) => {
                let v = self.compile_expr(e)?;
                self.call_press_println(&v);
                self.call_release(&v);
                Ok(self.null_box())
            }
            Expr::FunctionCall(name, args) => {
                let fv = self
                    .functions
                    .get(name)
                    .ok_or_else(|| format!("unknown function: {}", name))?;
                let fv_clone = fv.clone();
                let mut arg_vals = Vec::new();
                for a in args {
                    // Argument references are transferred to the callee, which
                    // binds (and later releases) them as parameters.
                    let v = self.compile_expr(a)?;
                    arg_vals.push(v.as_basic_value_enum().into());
                }
                let call = self
                    .builder
                    .build_call(fv_clone, &arg_vals, &format!("call_{}", name))
                    .map_err(|e| format!("call {}: {}", name, e))?;
                match call.try_as_basic_value() {
                    ValueKind::Basic(bv) => Ok(bv),
                    _ => Err("function did not return a basic value".into()),
                }
            }
            Expr::Block(exprs) => {
                let mut last = self.null_box();
                for (i, e) in exprs.iter().enumerate() {
                    let v = self.compile_expr(e)?;
                    if i + 1 != exprs.len() {
                        self.call_release(&v);
                    }
                    last = v;
                }
                Ok(last)
            }
            Expr::Steal {
                library,
                language,
                command,
            } => {
                // `steal{}` only records the install; the string arguments are
                // immortal literals and the returned object is immortal too.
                let lib_ptr = self.string_ptr(library);
                let lang_ptr = self.string_ptr(language);
                let (cmd_ptr, cmd_len) = match command {
                    Some(cmd) => (
                        self.string_ptr(cmd),
                        self.i64.const_int(cmd.len() as u64, false),
                    ),
                    None => (self.i8_ptr.const_null(), self.i64.const_int(0, false)),
                };
                let args = vec![
                    BasicMetadataValueEnum::PointerValue(lib_ptr),
                    BasicMetadataValueEnum::PointerValue(lang_ptr),
                    BasicMetadataValueEnum::PointerValue(cmd_ptr),
                    BasicMetadataValueEnum::IntValue(cmd_len),
                ];
                let call = self
                    .builder
                    .build_call(self.press_steal.clone(), &args, "steal")
                    .map_err(|e| format!("press_steal: {}", e))?;
                match call.try_as_basic_value() {
                    ValueKind::Basic(bv) => Ok(bv),
                    _ => Err("press_steal did not return a value".into()),
                }
            }
            Expr::ForeignCall {
                function,
                args,
                language,
            } => {
                // `obj.method(args)@lang` with `obj` bound in press code sends that
                // value as the receiver; anything else is resolved inside the
                // foreign ecosystem (`pygame.draw.rect` -> module `pygame`).
                let (receiver, method) = match function.split_once('.') {
                    Some((head, tail)) => match self.named_values.get(head) {
                        Some(v) => {
                            let p = match v {
                                BasicValueEnum::PointerValue(p) => *p,
                                _ => self.i8_ptr.const_null(),
                            };
                            (p, tail.to_string())
                        }
                        None => (self.i8_ptr.const_null(), function.clone()),
                    },
                    None => (self.i8_ptr.const_null(), function.clone()),
                };
                let mut arg_vals = Vec::new();
                for a in args {
                    let v = self.compile_expr(a)?;
                    arg_vals.push(v);
                }
                let count = arg_vals.len() as u32;
                let arr_ty = self.i8_ptr.array_type(count.max(1));
                let arr = self
                    .builder
                    .build_alloca(arr_ty, "fargs")
                    .map_err(|e| format!("foreign args alloca: {}", e))?;
                for (i, v) in arg_vals.iter().enumerate() {
                    let slot = unsafe {
                        self.builder.build_gep(
                            arr_ty,
                            arr,
                            &[
                                self.i32.const_int(0, false),
                                self.i32.const_int(i as u64, false),
                            ],
                            "farg",
                        )
                    }
                    .map_err(|e| format!("foreign args gep: {}", e))?;
                    let p = match v {
                        BasicValueEnum::PointerValue(p) => *p,
                        _ => self.i8_ptr.const_null(),
                    };
                    self.builder
                        .build_store(slot, p)
                        .map_err(|e| format!("foreign args store: {}", e))?;
                }

                let name_ptr = self.string_ptr(&method);
                let lang_ptr = self.string_ptr(language);
                let call_args = [
                    BasicMetadataValueEnum::PointerValue(name_ptr),
                    BasicMetadataValueEnum::PointerValue(lang_ptr),
                    BasicMetadataValueEnum::PointerValue(receiver),
                    BasicMetadataValueEnum::PointerValue(arr),
                    BasicMetadataValueEnum::IntValue(
                        self.i64.const_int(arg_vals.len() as u64, false),
                    ),
                ];
                let call = self
                    .builder
                    .build_call(self.press_foreign.clone(), &call_args, "foreign")
                    .map_err(|e| format!("press_foreign: {}", e))?;
                match call.try_as_basic_value() {
                    ValueKind::Basic(bv) => Ok(bv),
                    _ => Err("press_foreign did not return a value".into()),
                }
            }
            Expr::BinaryOp { op, left, right } => self.compile_binary_op(op, left, right),
            Expr::Import { module, .. } => {
                let module_path = std::env::current_dir()
                    .unwrap_or_else(|_| std::path::PathBuf::from("."))
                    .join(format!("{}.pressl", module));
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
                if !module_path.exists() {
                    return Err(format!(
                        "module '{}' not found at {}",
                        module,
                        module_path.display()
                    ));
                }
                self.import_stack.push(canonical);
                let source = std::fs::read_to_string(&module_path)
                    .map_err(|e| format!("failed to read module '{}': {}", module, e))?;
                let lines: Vec<&str> = source.lines().collect();
                for line in &lines {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    if line.starts_with("def ") {
                        let mut env = crate::parser::Environment {
                            variables: HashMap::new(),
                            functions: HashMap::new(),
                        };
                        let (expr, _) = crate::parser::parse_def(line, 0, &mut env)
                            .map_err(|e| format!("parse error in imported def '{}': {}", module, e))?;
                        if let Expr::FunctionDef(name, params, body) = expr {
                            self.declare_function(&name, &params)?;
                            self.compile_function_body(&name, &params, &body)?;
                        }
                    }
                    // Non-def lines in imported modules are not compiled (they
                    // would be top-level expressions; imports only bring in functions).
                }
                self.import_stack.pop();
                Ok(self.null_box())
            }
            Expr::Return(e) => {
                let v = self.compile_expr(e)?;
                self.builder
                    .build_return(Some(&v))
                    .map_err(|e| format!("return: {}", e))?;
                // After a return, the builder is positioned at the return
                // instruction. We need to continue with a null box as a
                // placeholder (the actual return already happened).
                Ok(v)
            }
        }
    }

    fn compile_binary_op(
        &mut self,
        op: &crate::expr::BinOp,
        left: &Expr,
        right: &Expr,
    ) -> Result<BasicValueEnum<'ctx>, String> {
        let lv = self.compile_expr(left)?;
        let rv = self.compile_expr(right)?;
        let lf = self.load_num(&lv);
        let rf = self.load_num(&rv);

        let result = match op {
            BinOp::Add => self.builder.build_float_add(lf, rf, "add").unwrap(),
            BinOp::Sub => self.builder.build_float_sub(lf, rf, "sub").unwrap(),
            BinOp::Mul => self.builder.build_float_mul(lf, rf, "mul").unwrap(),
            BinOp::Div => self.builder.build_float_div(lf, rf, "div").unwrap(),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let cmp = match op {
                    BinOp::Eq => self
                        .builder
                        .build_float_compare(FloatPredicate::OEQ, lf, rf, "eq")
                        .unwrap(),
                    BinOp::Ne => self
                        .builder
                        .build_float_compare(FloatPredicate::ONE, lf, rf, "ne")
                        .unwrap(),
                    BinOp::Lt => self
                        .builder
                        .build_float_compare(FloatPredicate::OLT, lf, rf, "lt")
                        .unwrap(),
                    BinOp::Le => self
                        .builder
                        .build_float_compare(FloatPredicate::OLE, lf, rf, "le")
                        .unwrap(),
                    BinOp::Gt => self
                        .builder
                        .build_float_compare(FloatPredicate::OGT, lf, rf, "gt")
                        .unwrap(),
                    BinOp::Ge => self
                        .builder
                        .build_float_compare(FloatPredicate::OGE, lf, rf, "ge")
                        .unwrap(),
                    _ => unreachable!(),
                };
                // Operands are consumed by the comparison.
                self.call_release(&lv);
                self.call_release(&rv);
                return self.make_bool_from_i1(cmp);
            }
        };
        self.call_release(&lv);
        self.call_release(&rv);
        Ok(self.make_number(result))
    }

    /// Allocate a fresh heap object with refcount 1 and return its `i8*`.
    fn make_number(&self, n: FloatValue<'ctx>) -> BasicValueEnum<'ctx> {
        self.call_alloc(
            self.i64.const_int(1, false),
            self.i32.const_int(1, false),
            n,
            self.i8_ptr.const_null(),
        )
    }

    fn make_bool_from_i1(&self, b: IntValue<'ctx>) -> Result<BasicValueEnum<'ctx>, String> {
        let one = self.f64.const_float(1.0);
        let zero = self.f64.const_float(0.0);
        let num = self
            .builder
            .build_select(b, one, zero, "bnum")
            .map_err(|e| e.to_string())?;
        let num = match num {
            BasicValueEnum::FloatValue(f) => f,
            _ => unreachable!(),
        };
        Ok(self.call_alloc(
            self.i64.const_int(1, false),
            self.i32.const_int(3, false),
            num,
            self.i8_ptr.const_null(),
        ))
    }

    fn call_truthy(&self, val: &BasicValueEnum<'ctx>) -> IntValue<'ctx> {
        let call = self
            .builder
            .build_call(
                self.press_truthy.clone(),
                &[val.as_basic_value_enum().into()],
                "truthy",
            )
            .map_err(|e| format!("press_truthy: {}", e))
            .unwrap();
        match call.try_as_basic_value() {
            ValueKind::Basic(BasicValueEnum::IntValue(iv)) => iv,
            _ => unreachable!("press_truthy did not return i1"),
        }
    }

    fn call_press_print(&self, val: &BasicValueEnum<'ctx>) {
        let call = self
            .builder
            .build_call(
                self.press_print.clone(),
                &[val.as_basic_value_enum().into()],
                "print",
            )
            .map_err(|e| format!("press_print: {}", e))
            .unwrap();
        let _ = call.try_as_basic_value();
    }

    fn call_press_println(&self, val: &BasicValueEnum<'ctx>) {
        let call = self
            .builder
            .build_call(
                self.press_println.clone(),
                &[val.as_basic_value_enum().into()],
                "println",
            )
            .map_err(|e| format!("press_println: {}", e))
            .unwrap();
        let _ = call.try_as_basic_value();
    }

    /// Bitcast an `%obj*` to the `i8*` value ABI.
    fn bitcast_obj(&self, p: PointerValue<'ctx>) -> PointerValue<'ctx> {
        match self
            .builder
            .build_bit_cast(p, self.i8_ptr.clone(), "objp")
            .unwrap()
        {
            BasicValueEnum::PointerValue(p) => p,
            _ => unreachable!(),
        }
    }

    /// Bitcast an `i8*` value back to `%obj*` for field access. Under opaque
    /// pointers the two are the same type, so this is an identity bitcast.
    fn obj_ptr(&self, p: PointerValue<'ctx>) -> PointerValue<'ctx> {
        match self
            .builder
            .build_bit_cast(p, self.i8_ptr.clone(), "obj")
            .unwrap()
        {
            BasicValueEnum::PointerValue(p) => p,
            _ => unreachable!(),
        }
    }

    /// Load the full header of an object value.
    fn load_obj(
        &self,
        ptr: &BasicValueEnum<'ctx>,
    ) -> (IntValue<'ctx>, FloatValue<'ctx>, PointerValue<'ctx>) {
        let p = match ptr {
            BasicValueEnum::PointerValue(p) => *p,
            _ => unreachable!("value is not a pointer"),
        };
        let objp = self.obj_ptr(p);
        let loaded = self
            .builder
            .build_load(self.val_type.clone(), objp, "obj")
            .unwrap();
        let sv = match loaded {
            BasicValueEnum::StructValue(s) => s,
            _ => unreachable!(),
        };
        let tag = match self.builder.build_extract_value(sv, 1, "tag").unwrap() {
            BasicValueEnum::IntValue(i) => i,
            _ => unreachable!(),
        };
        let num = match self.builder.build_extract_value(sv, 2, "num").unwrap() {
            BasicValueEnum::FloatValue(f) => f,
            _ => unreachable!(),
        };
        let payload = match self.builder.build_extract_value(sv, 3, "payload").unwrap() {
            BasicValueEnum::PointerValue(p) => p,
            _ => unreachable!(),
        };
        (tag, num, payload)
    }

    /// Load just the numeric payload of a value.
    fn load_num(&self, ptr: &BasicValueEnum<'ctx>) -> FloatValue<'ctx> {
        let p = match ptr {
            BasicValueEnum::PointerValue(p) => *p,
            _ => unreachable!("value is not a pointer"),
        };
        let objp = self.obj_ptr(p);
        let loaded = self
            .builder
            .build_load(self.val_type.clone(), objp, "obj")
            .unwrap();
        let sv = match loaded {
            BasicValueEnum::StructValue(s) => s,
            _ => unreachable!(),
        };
        match self.builder.build_extract_value(sv, 2, "num").unwrap() {
            BasicValueEnum::FloatValue(f) => f,
            _ => unreachable!(),
        }
    }

    fn call_alloc(
        &self,
        rc: IntValue<'ctx>,
        tag: IntValue<'ctx>,
        num: FloatValue<'ctx>,
        payload: PointerValue<'ctx>,
    ) -> BasicValueEnum<'ctx> {
        let call = self
            .builder
            .build_call(
                self.press_alloc.clone(),
                &[
                    rc.as_basic_value_enum().into(),
                    tag.as_basic_value_enum().into(),
                    num.as_basic_value_enum().into(),
                    payload.as_basic_value_enum().into(),
                ],
                "alloc",
            )
            .unwrap();
        match call.try_as_basic_value() {
            ValueKind::Basic(bv) => bv,
            _ => unreachable!(),
        }
    }

    fn call_retain(&self, v: &BasicValueEnum<'ctx>) -> BasicValueEnum<'ctx> {
        let call = self
            .builder
            .build_call(
                self.press_retain.clone(),
                &[v.as_basic_value_enum().into()],
                "retain",
            )
            .unwrap();
        match call.try_as_basic_value() {
            ValueKind::Basic(bv) => bv,
            _ => unreachable!(),
        }
    }

    fn call_release(&self, v: &BasicValueEnum<'ctx>) {
        let call = self
            .builder
            .build_call(
                self.press_release.clone(),
                &[v.as_basic_value_enum().into()],
                "release",
            )
            .unwrap();
        let _ = call.try_as_basic_value();
    }

    // ---- Box constructors --------------------------------------------------
    //
    // Literals become immortal read-only globals (rc = IMMORTAL_RC); only
    // computed values (make_number/make_bool_from_i1) allocate on the heap.

    fn null_box(&mut self) -> BasicValueEnum<'ctx> {
        self.immortal_obj("null".to_string(), |cg| {
            cg.const_obj(IMMORTAL_RC, 0, 0.0, cg.i8_ptr.const_null())
        })
    }

    fn number_box(&mut self, n: f64) -> BasicValueEnum<'ctx> {
        let key = format!("n{}", n.to_bits());
        self.immortal_obj(key, |cg| {
            cg.const_obj(IMMORTAL_RC, 1, n, cg.i8_ptr.const_null())
        })
    }

    fn bool_box(&mut self, b: bool) -> BasicValueEnum<'ctx> {
        let key = format!("b{}", b);
        self.immortal_obj(key, |cg| {
            cg.const_obj(
                IMMORTAL_RC,
                3,
                if b { 1.0 } else { 0.0 },
                cg.i8_ptr.const_null(),
            )
        })
    }

    fn string_box(&mut self, s: &str) -> BasicValueEnum<'ctx> {
        // The string bytes live in their own read-only global; the object global
        // references it, so one immortal object covers both.
        let p = self.string_ptr(s);
        let key = format!("s{}", s);
        self.immortal_obj(key, |cg| cg.const_obj(IMMORTAL_RC, 2, 0.0, p))
    }

    /// Build a constant `%obj` value.
    fn const_obj(
        &self,
        rc: u64,
        tag: u64,
        num: f64,
        payload: PointerValue<'ctx>,
    ) -> StructValue<'ctx> {
        self.ctx.const_struct(
            &[
                BasicValueEnum::IntValue(self.i64.const_int(rc, false)),
                BasicValueEnum::IntValue(self.i32.const_int(tag, false)),
                BasicValueEnum::FloatValue(self.f64.const_float(num)),
                BasicValueEnum::PointerValue(payload),
            ],
            false,
        )
    }

    /// Return the `i8*` to an immortal object, creating the read-only global on
    /// first use. `build` constructs the constant initializer.
    fn immortal_obj<F>(&mut self, key: String, build: F) -> BasicValueEnum<'ctx>
    where
        F: FnOnce(&Self) -> StructValue<'ctx>,
    {
        if let Some(g) = self.immortal.get(&key) {
            let p = g.as_pointer_value();
            return BasicValueEnum::PointerValue(self.bitcast_obj(p));
        }
        let init = build(self);
        let g = self.module.add_global(
            self.val_type.clone(),
            None,
            &format!("imm_{}", self.immortal.len()),
        );
        g.set_initializer(&init);
        g.set_constant(true);
        self.immortal.insert(key, g);
        let p = g.as_pointer_value();
        BasicValueEnum::PointerValue(self.bitcast_obj(p))
    }

    fn string_ptr(&mut self, s: &str) -> PointerValue<'ctx> {
        if let Some(g) = self.strings.get(s) {
            return g.as_pointer_value();
        }
        let g = self
            .builder
            .build_global_string_ptr(s, &format!("str_{}", self.strings.len()))
            .expect("build_global_string_ptr failed");
        self.strings.insert(s.to_string(), g);
        g.as_pointer_value()
    }

    // ---- Runtime stub bodies ----------------------------------------------

    fn build_press_alloc_body(&self) {
        let entry = self
            .ctx
            .append_basic_block(self.press_alloc.clone(), "entry");
        self.builder.position_at_end(entry);
        let rc = self.press_alloc.get_nth_param(0).unwrap();
        let tag = self.press_alloc.get_nth_param(1).unwrap();
        let num = self.press_alloc.get_nth_param(2).unwrap();
        let payload = self.press_alloc.get_nth_param(3).unwrap();
        let rc_iv = match rc {
            BasicValueEnum::IntValue(i) => i,
            _ => unreachable!(),
        };
        let tag_iv = match tag {
            BasicValueEnum::IntValue(i) => i,
            _ => unreachable!(),
        };
        let num_fv = match num {
            BasicValueEnum::FloatValue(f) => f,
            _ => unreachable!(),
        };
        let payload_pv = match payload {
            BasicValueEnum::PointerValue(p) => p,
            _ => unreachable!(),
        };

        let size = self.val_type.size_of().expect("object size");
        let raw = self
            .builder
            .build_call(
                self.malloc.clone(),
                &[BasicMetadataValueEnum::IntValue(size)],
                "raw",
            )
            .unwrap();
        let raw = match raw.try_as_basic_value() {
            ValueKind::Basic(BasicValueEnum::PointerValue(p)) => p,
            _ => unreachable!(),
        };
        let objp = self.obj_ptr(raw);

        let rc_ptr = self
            .builder
            .build_struct_gep(self.val_type.clone(), objp, 0, "rcp")
            .unwrap();
        self.builder.build_store(rc_ptr, rc_iv).unwrap();
        let tag_ptr = self
            .builder
            .build_struct_gep(self.val_type.clone(), objp, 1, "tagp")
            .unwrap();
        self.builder.build_store(tag_ptr, tag_iv).unwrap();
        let num_ptr = self
            .builder
            .build_struct_gep(self.val_type.clone(), objp, 2, "nump")
            .unwrap();
        self.builder.build_store(num_ptr, num_fv).unwrap();
        let pay_ptr = self
            .builder
            .build_struct_gep(self.val_type.clone(), objp, 3, "payp")
            .unwrap();
        self.builder.build_store(pay_ptr, payload_pv).unwrap();

        let res = self.bitcast_obj(objp);
        self.builder
            .build_return(Some(&res.as_basic_value_enum()))
            .unwrap();
    }

    fn build_press_retain_body(&self) {
        let entry = self
            .ctx
            .append_basic_block(self.press_retain.clone(), "entry");
        self.builder.position_at_end(entry);
        let arg = match self.press_retain.get_first_param().unwrap() {
            BasicValueEnum::PointerValue(p) => p,
            _ => unreachable!(),
        };
        let objp = self.obj_ptr(arg);
        let rc_ptr = self
            .builder
            .build_struct_gep(self.val_type.clone(), objp, 0, "rcp")
            .unwrap();
        let rc = match self
            .builder
            .build_load(self.i64.clone(), rc_ptr, "rc")
            .unwrap()
        {
            BasicValueEnum::IntValue(i) => i,
            _ => unreachable!(),
        };
        let is_immortal = self
            .builder
            .build_int_compare(
                IntPredicate::EQ,
                rc,
                self.i64.const_int(IMMORTAL_RC, false),
                "immortal",
            )
            .unwrap();

        let noop = self
            .ctx
            .append_basic_block(self.press_retain.clone(), "retain_noop");
        let inc = self
            .ctx
            .append_basic_block(self.press_retain.clone(), "retain_inc");
        self.builder
            .build_conditional_branch(is_immortal, noop, inc)
            .unwrap();

        self.builder.position_at_end(noop);
        self.builder
            .build_return(Some(&arg.as_basic_value_enum()))
            .unwrap();

        self.builder.position_at_end(inc);
        let one = self.i64.const_int(1, false);
        let rc2 = self.builder.build_int_add(rc, one, "rc2").unwrap();
        self.builder.build_store(rc_ptr, rc2).unwrap();
        self.builder
            .build_return(Some(&arg.as_basic_value_enum()))
            .unwrap();
    }

    fn build_press_release_body(&self) {
        let entry = self
            .ctx
            .append_basic_block(self.press_release.clone(), "entry");
        self.builder.position_at_end(entry);
        let arg = match self.press_release.get_first_param().unwrap() {
            BasicValueEnum::PointerValue(p) => p,
            _ => unreachable!(),
        };
        let objp = self.obj_ptr(arg);
        let rc_ptr = self
            .builder
            .build_struct_gep(self.val_type.clone(), objp, 0, "rcp")
            .unwrap();
        let rc = match self
            .builder
            .build_load(self.i64.clone(), rc_ptr, "rc")
            .unwrap()
        {
            BasicValueEnum::IntValue(i) => i,
            _ => unreachable!(),
        };
        let is_immortal = self
            .builder
            .build_int_compare(
                IntPredicate::EQ,
                rc,
                self.i64.const_int(IMMORTAL_RC, false),
                "immortal",
            )
            .unwrap();

        let done = self
            .ctx
            .append_basic_block(self.press_release.clone(), "release_done");
        let dec = self
            .ctx
            .append_basic_block(self.press_release.clone(), "release_dec");
        self.builder
            .build_conditional_branch(is_immortal, done, dec)
            .unwrap();

        self.builder.position_at_end(dec);
        let one = self.i64.const_int(1, false);
        let rc2 = self.builder.build_int_sub(rc, one, "rc2").unwrap();
        self.builder.build_store(rc_ptr, rc2).unwrap();
        let is_zero = self
            .builder
            .build_int_compare(IntPredicate::EQ, rc2, self.i64.const_int(0, false), "zero")
            .unwrap();
        let dofree = self
            .ctx
            .append_basic_block(self.press_release.clone(), "release_free");
        self.builder
            .build_conditional_branch(is_zero, dofree, done)
            .unwrap();

        self.builder.position_at_end(dofree);
        self.builder
            .build_call(
                self.free.clone(),
                &[BasicMetadataValueEnum::PointerValue(arg)],
                "free",
            )
            .unwrap();
        self.builder.build_unconditional_branch(done).unwrap();

        self.builder.position_at_end(done);
        self.builder.build_return(None).unwrap();
    }

    fn build_press_print_body(&self) {
        let entry = self
            .ctx
            .append_basic_block(self.press_print.clone(), "entry");
        self.builder.position_at_end(entry);
        let arg = self.press_print.get_first_param().unwrap();
        let (tag, number, str_ptr) = self.load_obj(&arg);

        let null_blk = self
            .ctx
            .append_basic_block(self.press_print.clone(), "null");
        let num_blk = self
            .ctx
            .append_basic_block(self.press_print.clone(), "number");
        let str_blk = self
            .ctx
            .append_basic_block(self.press_print.clone(), "string");
        let bool_blk = self
            .ctx
            .append_basic_block(self.press_print.clone(), "bool");
        let merge = self
            .ctx
            .append_basic_block(self.press_print.clone(), "after");

        self.builder
            .build_switch(
                tag,
                null_blk,
                &[
                    (self.i32.const_int(0, false), null_blk),
                    (self.i32.const_int(1, false), num_blk),
                    (self.i32.const_int(2, false), str_blk),
                    (self.i32.const_int(3, false), bool_blk),
                ],
            )
            .unwrap();

        self.builder.position_at_end(null_blk);
        self.emit_printf("Null\n");
        self.builder.build_unconditional_branch(merge).unwrap();

        self.builder.position_at_end(num_blk);
        let fmt = self
            .builder
            .build_global_string_ptr("Number(%.6g)\n", "pfn_fmt")
            .expect("printf format");
        self.builder
            .build_call(
                self.printf.clone(),
                &[
                    BasicMetadataValueEnum::PointerValue(fmt.as_pointer_value()),
                    BasicMetadataValueEnum::FloatValue(number),
                ],
                "pfn",
            )
            .unwrap();
        self.builder.build_unconditional_branch(merge).unwrap();

        self.builder.position_at_end(str_blk);
        let fmt2 = self
            .builder
            .build_global_string_ptr("String(\"%s\")\n", "pfs_fmt")
            .expect("printf format");
        self.builder
            .build_call(
                self.printf.clone(),
                &[
                    BasicMetadataValueEnum::PointerValue(fmt2.as_pointer_value()),
                    BasicMetadataValueEnum::PointerValue(str_ptr),
                ],
                "pfs",
            )
            .unwrap();
        self.builder.build_unconditional_branch(merge).unwrap();

        self.builder.position_at_end(bool_blk);
        let is_true = self
            .builder
            .build_float_compare(
                FloatPredicate::OEQ,
                number,
                self.f64.const_float(1.0),
                "is_true",
            )
            .unwrap();
        let bt = self
            .ctx
            .append_basic_block(self.press_print.clone(), "booltrue");
        let bf = self
            .ctx
            .append_basic_block(self.press_print.clone(), "boolfalse");
        self.builder
            .build_conditional_branch(is_true, bt, bf)
            .unwrap();
        self.builder.position_at_end(bt);
        self.emit_printf("Boolean(true)\n");
        self.builder.build_unconditional_branch(merge).unwrap();
        self.builder.position_at_end(bf);
        self.emit_printf("Boolean(false)\n");
        self.builder.build_unconditional_branch(merge).unwrap();

        self.builder.position_at_end(merge);
        self.builder.build_return(None).unwrap();
    }

    fn build_press_truthy_body(&self) {
        let entry = self
            .ctx
            .append_basic_block(self.press_truthy.clone(), "entry");
        self.builder.position_at_end(entry);
        let arg = self.press_truthy.get_first_param().unwrap();
        let (tag, number, str_ptr) = self.load_obj(&arg);

        let null_blk = self
            .ctx
            .append_basic_block(self.press_truthy.clone(), "null");
        let num_blk = self
            .ctx
            .append_basic_block(self.press_truthy.clone(), "num");
        let str_blk = self
            .ctx
            .append_basic_block(self.press_truthy.clone(), "str");
        let bool_blk = self
            .ctx
            .append_basic_block(self.press_truthy.clone(), "bool");
        let merge = self
            .ctx
            .append_basic_block(self.press_truthy.clone(), "merge");
        let bfalse = self
            .ctx
            .append_basic_block(self.press_truthy.clone(), "bfalse");

        self.builder
            .build_switch(
                tag,
                null_blk,
                &[
                    (self.i32.const_int(0, false), null_blk),
                    (self.i32.const_int(1, false), num_blk),
                    (self.i32.const_int(2, false), str_blk),
                    (self.i32.const_int(3, false), bool_blk),
                ],
            )
            .unwrap();

        self.builder.position_at_end(null_blk);
        self.builder
            .build_return(Some(&self.i1.const_int(0, false).as_basic_value_enum()))
            .unwrap();

        self.builder.position_at_end(num_blk);
        let nonzero = self
            .builder
            .build_float_compare(
                FloatPredicate::UNE,
                number,
                self.f64.const_float(0.0),
                "nonzero",
            )
            .unwrap();
        self.builder
            .build_conditional_branch(nonzero, merge, bfalse)
            .unwrap();
        self.builder.position_at_end(bfalse);
        self.builder
            .build_return(Some(&self.i1.const_int(0, false).as_basic_value_enum()))
            .unwrap();

        self.builder.position_at_end(str_blk);
        let str_is_null = self.builder.build_is_null(str_ptr, "strnull").unwrap();
        let snnull = self
            .ctx
            .append_basic_block(self.press_truthy.clone(), "strnull");
        let sload = self
            .ctx
            .append_basic_block(self.press_truthy.clone(), "sload");
        self.builder
            .build_conditional_branch(str_is_null, snnull, sload)
            .unwrap();
        self.builder.position_at_end(snnull);
        self.builder
            .build_return(Some(&self.i1.const_int(0, false).as_basic_value_enum()))
            .unwrap();
        self.builder.position_at_end(sload);
        let first_loaded = self
            .builder
            .build_load(self.i8.clone(), str_ptr, "firstbyte")
            .unwrap();
        let first = match first_loaded {
            BasicValueEnum::IntValue(iv) => iv,
            _ => unreachable!(),
        };
        let empty = self
            .builder
            .build_int_compare(
                IntPredicate::EQ,
                first,
                self.i8.const_int(0, false),
                "empty",
            )
            .unwrap();
        let sempty = self
            .ctx
            .append_basic_block(self.press_truthy.clone(), "sempty");
        self.builder
            .build_conditional_branch(empty, sempty, merge)
            .unwrap();
        self.builder.position_at_end(sempty);
        self.builder
            .build_return(Some(&self.i1.const_int(0, false).as_basic_value_enum()))
            .unwrap();

        self.builder.position_at_end(bool_blk);
        let is_true = self
            .builder
            .build_float_compare(
                FloatPredicate::OEQ,
                number,
                self.f64.const_float(1.0),
                "is_true",
            )
            .unwrap();
        self.builder
            .build_conditional_branch(is_true, merge, bfalse)
            .unwrap();

        self.builder.position_at_end(merge);
        self.builder
            .build_return(Some(&self.i1.const_int(1, false).as_basic_value_enum()))
            .unwrap();
    }

    fn build_press_steal_body(&mut self) {
        // `steal{}` is the install/record site only. The runtime integration path
        // for `func(args)@lang` is `press_foreign` below; `press_steal` does not
        // call into the installed library. It returns an immortal string object.
        let entry = self
            .ctx
            .append_basic_block(self.press_steal.clone(), "entry");
        self.builder.position_at_end(entry);
        let p = self.string_ptr("steal{} recorded (install-only; no runtime binding)");
        let obj = self.const_obj(IMMORTAL_RC, 2, 0.0, p);
        let g = self
            .module
            .add_global(self.val_type.clone(), None, "steal_obj");
        g.set_initializer(&obj);
        g.set_constant(true);
        let res = self.bitcast_obj(g.as_pointer_value());
        self.builder
            .build_return(Some(&res.as_basic_value_enum()))
            .unwrap();
    }

    fn build_press_println_body(&self) {
        let entry = self
            .ctx
            .append_basic_block(self.press_println.clone(), "entry");
        self.builder.position_at_end(entry);
        let arg = self.press_println.get_first_param().unwrap();
        // Print the value (reusing the same tagged dispatch as press_print).
        self.call_press_print(&arg);
        // Print a newline so printed values are visually separated.
        self.emit_printf("\n");
        self.builder.build_return(None).unwrap();
    }

    fn emit_printf(&self, fmt: &str) {
        let s = self
            .builder
            .build_global_string_ptr(fmt, "pf")
            .expect("printf format");
        self.builder
            .build_call(
                self.printf.clone(),
                &[BasicMetadataValueEnum::PointerValue(s.as_pointer_value())],
                "pf",
            )
            .unwrap();
    }
}
