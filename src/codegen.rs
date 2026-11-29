use std::collections::HashMap;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::builder::Builder;
use inkwell::values::{
    BasicValue, BasicValueEnum, BasicMetadataValueEnum,
    FunctionValue, GlobalValue, IntValue, PointerValue, StructValue, ValueKind,
};
use inkwell::types::{
    BasicMetadataTypeEnum, PointerType, StructType,
    IntType, FloatType,
};
use inkwell::values::FloatValue;
use inkwell::AddressSpace;
use inkwell::IntPredicate;
use inkwell::FloatPredicate;
use crate::expr::{BinOp, Expr};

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
    val_type: StructType<'ctx>,
    printf: FunctionValue<'ctx>,
    press_print: FunctionValue<'ctx>,
    press_truthy: FunctionValue<'ctx>,
    press_steal: FunctionValue<'ctx>,
    press_foreign: FunctionValue<'ctx>,
    press_println: FunctionValue<'ctx>,
    strings: HashMap<String, GlobalValue<'ctx>>,
    functions: HashMap<String, FunctionValue<'ctx>>,
    named_values: HashMap<String, BasicValueEnum<'ctx>>,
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
        let val_type = ctx.struct_type(&[i32.into(), f64.into(), i8_ptr.into()], false);

        let printf_ty = i32.fn_type(&[i8_ptr.into()], true);
        let printf = module.add_function("printf", printf_ty, None);

        let pp_ty = void.fn_type(&[val_type.into()], false);
        let press_print = module.add_function("press_print", pp_ty, None);

        let pt_ty = i1.fn_type(&[val_type.into()], false);
        let press_truthy = module.add_function("press_truthy", pt_ty, None);

        let ps_ty = val_type.fn_type(
            &[i8_ptr.into(), i8_ptr.into(), i8_ptr.into(), i64.into()],
            false,
        );
        let press_steal = module.add_function("press_steal", ps_ty, None);

        let pf_ty = val_type.fn_type(
            &[i8_ptr.into(), i8_ptr.into(), i8_ptr.into(), i64.into(), i8_ptr.into(), i64.into(), i64.into()],
            false,
        );
        let press_foreign = module.add_function("press_foreign", pf_ty, None);

        let ppl_ty = void.fn_type(&[val_type.into()], false);
        let press_println = module.add_function("press_println", ppl_ty, None);

        let cg = Codegen {
            ctx, module, builder, i32, i64, i8, i8_ptr, f64, i1, val_type,
            printf,             press_print, press_truthy, press_steal, press_foreign, press_println,
            strings: HashMap::new(), functions: HashMap::new(), named_values: HashMap::new(),
        };
        cg.build_press_print_body();
        cg.build_press_truthy_body();
        cg.build_press_steal_body();
        cg.build_press_foreign_body();
        cg.build_press_println_body();
        cg
    }

    pub fn module(&self) -> &Module<'ctx> { &self.module }

    pub fn compile_entry(&mut self, source: &str) -> Result<(), String> {
        let lines: Vec<&str> = source.lines().collect();
        let mut body_lines: Vec<Expr> = Vec::new();
        let mut fn_defs: Vec<(String, Vec<String>, Expr)> = Vec::new();
        for line in &lines {
            let line = line.trim();
            if line.is_empty() { continue; }
            if line.starts_with("def ") {
                let mut env = crate::parser::Environment {
                    variables: HashMap::new(),
                    functions: HashMap::new(),
                };
                // `parse_def` expects the input to start with `def ` itself, so
                // pass the whole line rather than a pre-stripped slice.
                let (expr, _) = crate::parser::parse_def(line, 0, &mut env)
                    .map_err(|e| format!("parse error in def: {}", e))?;
                if let Expr::FunctionDef(name, params, body) = expr {
                    fn_defs.push((name, params, *body));
                } else { return Err("expected FunctionDef".into()); }
            } else {
                let (expr, end) = crate::parser::parse_expr(line, 0)
                    .map_err(|e| format!("parse error: {}", e))?;
                if !line[end..].trim().is_empty() { return Err("trailing input after expression".into()); }
                body_lines.push(expr);
            }
        }
        for (name, params, _) in &fn_defs { self.declare_function(name, params)?; }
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
        for (name, params, body) in &fn_defs { self.compile_function_body(name, params, body)?; }
        // compile_function_body leaves the builder positioned inside the last
        // user function, so return to `main`'s entry block for the top-level body.
        self.builder.position_at_end(main_entry);
        if !body_lines.is_empty() {
            let mut last = None;
            let mut last_was_print = false;
            for expr in &body_lines {
                if matches!(expr, Expr::Print(_)) {
                    last_was_print = true;
                } else {
                    last_was_print = false;
                }
                last = Some(self.compile_expr(expr)?);
            }
            if !last_was_print {
                self.call_press_print(&last.unwrap())?;
            }
        }
        let mainexit = self.ctx.append_basic_block(main.clone(), "mainexit");
        // Terminate the current block (either `main`'s entry, or the exit block
        // left behind by the last top-level expression) by branching to `mainexit`.
        self.builder.build_unconditional_branch(mainexit).unwrap();
        self.builder.position_at_end(mainexit);
        self.builder.build_return(Some(&self.i32.const_int(0, false).as_basic_value_enum())).ok();
        Ok(())
    }

    fn declare_function(&mut self, name: &str, params: &[String]) -> Result<FunctionValue<'ctx>, String> {
        if let Some(fv) = self.functions.get(name) {
            if fv.count_basic_blocks() > 0 { return Err(format!("duplicate definition of function `{}`", name)); }
            return Ok(fv.clone());
        }
        let pt_meta: Vec<BasicMetadataTypeEnum<'ctx>> =
            params.iter().map(|_| self.val_type.clone().into()).collect();
        let ft = self.val_type.clone().fn_type(&pt_meta, false);
        let fv = self.module.add_function(name, ft, None);
        self.functions.insert(name.to_string(), fv.clone());
        Ok(fv)
    }

    fn compile_function_body(&mut self, name: &str, params: &[String], body: &Expr) -> Result<(), String> {
        let fv = self.functions.get(name).unwrap();
        let entry = self.ctx.append_basic_block(fv.clone(), "entry");
        self.builder.position_at_end(entry);
        let mut saved: Vec<(String, Option<BasicValueEnum<'ctx>>)> = Vec::new();
        let n = fv.count_params() as usize;
        for i in 0..n {
            let pval = match fv.get_nth_param(i as u32) { Some(v) => v, None => return Err(format!("missing param {}", i)) };
            let pname = &params[i];
            let prev = self.named_values.insert(pname.clone(), pval);
            saved.push((pname.clone(), prev));
        }
        let body_val = self.compile_expr(body)?;
        self.builder.build_return(Some(&body_val)).map_err(|e| format!("return: {}", e))?;
        for (pname, prev) in saved {
            match prev {
                Some(p) => { self.named_values.insert(pname, p); }
                None => { self.named_values.remove(&pname); }
            }
        }
        Ok(())
    }

    fn compile_expr(&mut self, expr: &Expr) -> Result<BasicValueEnum<'ctx>, String> {
        match expr {
            Expr::Number(n) => Ok(self.number_box(*n).as_basic_value_enum()),
            Expr::String(s) => Ok(self.string_box(s).as_basic_value_enum()),
            Expr::Boolean(b) => Ok(self.bool_box(*b).as_basic_value_enum()),
            Expr::Null => Ok(self.null_box().as_basic_value_enum()),
            Expr::Variable(name) => self.named_values.get(name).cloned()
                .ok_or_else(|| format!("unknown variable: {}", name)),
            Expr::Let { bindings, body } => {
                let mut saved: Vec<(String, Option<BasicValueEnum<'ctx>>)> = Vec::new();
                for b in bindings {
                    let prev = self.named_values.insert(b.name.clone(), self.null_box().as_basic_value_enum());
                    saved.push((b.name.clone(), prev));
                }
                for b in bindings.iter() {
                    let v = match &b.default { Some(d) => self.compile_expr(d)?, None => self.null_box().as_basic_value_enum() };
                    self.named_values.insert(b.name.clone(), v);
                }
                let result = self.compile_expr(body)?;
                for (name, prev) in saved {
                    match prev {
                        Some(p) => { self.named_values.insert(name, p); }
                        None => { self.named_values.remove(&name); }
                    }
                }
                Ok(result)
            }
            Expr::IfCond(cond, then_b, else_b) => {
                let cond_val = self.compile_expr(cond)?;
                let c = self.call_truthy(&cond_val)?;
                let func = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let then_blk = self.ctx.append_basic_block(func.clone(), "then");
                let else_blk = else_b.as_ref().map(|_| self.ctx.append_basic_block(func.clone(), "else")).unwrap_or_else(|| then_blk);
                let merge = self.ctx.append_basic_block(func.clone(), "ifmerge");
                self.builder.build_conditional_branch(c, then_blk, else_blk).map_err(|e| e.to_string())?;
                self.builder.position_at_end(then_blk);
                let then_val = self.compile_expr(then_b)?;
                let tv = self.coerce_struct(&then_val)?;
                self.builder.build_unconditional_branch(merge).map_err(|e| e.to_string())?;
                self.builder.position_at_end(else_blk);
                let ev = if let Some(fb) = else_b.as_ref() {
                    let fb_val = self.compile_expr(fb)?;
                    let v = self.coerce_struct(&fb_val)?;
                    self.builder.build_unconditional_branch(merge).map_err(|e| e.to_string())?;
                    v
                } else {
                    self.builder.build_unconditional_branch(merge).map_err(|e| e.to_string())?;
                    self.null_box()
                };
                self.builder.position_at_end(merge);
                let phi = self.builder.build_phi(self.val_type.clone(), "ifphi").map_err(|e| e.to_string())?;
                phi.add_incoming(&[(&tv, then_blk), (&ev, else_blk)]);
                Ok(phi.as_basic_value())
            }
            Expr::Loop { condition, body } => {
                let func = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let header = self.ctx.append_basic_block(func.clone(), "loopheader");
                let body_blk = self.ctx.append_basic_block(func.clone(), "loopbody");
                let exit = self.ctx.append_basic_block(func.clone(), "loopexit");
                // Branch from the current block into the loop header so that the
                // current block (e.g. `main`'s entry) stays terminated.
                self.builder.build_unconditional_branch(header).map_err(|e| e.to_string())?;
                self.builder.position_at_end(header);
                let cond_val = self.compile_expr(condition)?;
                let c = self.call_truthy(&cond_val)?;
                self.builder.build_conditional_branch(c, body_blk, exit).map_err(|e| e.to_string())?;
                self.builder.position_at_end(body_blk);
                let _ = self.compile_expr(body)?;
                self.builder.build_unconditional_branch(header).map_err(|e| e.to_string())?;
                self.builder.position_at_end(exit);
                Ok(self.null_box().as_basic_value_enum())
            }
            Expr::FunctionDef(_, _, _) => Err("FunctionDef handled at top level".into()),
            Expr::Neg(e) => {
                let v = self.compile_expr(e)?;
                let sv = self.coerce_struct(&v)?;
                let num = self.builder.build_extract_value(sv, 1, "num").unwrap();
                let neg = match num {
                    BasicValueEnum::FloatValue(f) => self.builder.build_float_neg(f, "neg").unwrap(),
                    _ => return Err("neg operand must be a number".into()),
                };
                Ok(self.make_number(neg).as_basic_value_enum())
            }
            Expr::Update { name, value } => {
                let v = self.compile_expr(value)?;
                self.named_values.insert(name.clone(), v);
                Ok(v)
            }
            Expr::Print(e) => {
                let v = self.compile_expr(e)?;
                let call = self.builder.build_call(
                    self.press_println.clone(),
                    &[v.as_basic_value_enum().into()],
                    "println",
                ).map_err(|e| format!("press_println: {}", e))?;
                let _ = call.try_as_basic_value();
                Ok(self.null_box().as_basic_value_enum())
            }
            Expr::FunctionCall(name, args) => {
                let fv = self.functions.get(name).ok_or_else(|| format!("unknown function: {}", name))?;
                let fv_clone = fv.clone();
                let mut arg_vals = Vec::new();
                for a in args {
                    let v = self.compile_expr(a)?;
                    arg_vals.push(v.as_basic_value_enum().into());
                }
                let call = self.builder.build_call(fv_clone, &arg_vals, &format!("call_{}", name)).map_err(|e| format!("call {}: {}", name, e))?;
                match call.try_as_basic_value() {
                    ValueKind::Basic(bv) => Ok(bv),
                    _ => Err("function did not return a basic value".into()),
                }
            }
            Expr::Block(exprs) => {
                let mut last = self.null_box().as_basic_value_enum();
                for e in exprs { last = self.compile_expr(e)?; }
                Ok(last)
            }
            Expr::Steal { library, language, command } => {
                let lib_ptr = self.string_ptr(library);
                let lang_ptr = self.string_ptr(language);
                let (cmd_ptr, cmd_len) = match command {
                    Some(cmd) => (self.string_ptr(cmd), self.i64.const_int(cmd.len() as u64, false)),
                    None => (self.i8_ptr.const_null(), self.i64.const_int(0, false)),
                };
                let args = vec![
                    BasicMetadataValueEnum::PointerValue(lib_ptr),
                    BasicMetadataValueEnum::PointerValue(lang_ptr),
                    BasicMetadataValueEnum::PointerValue(cmd_ptr),
                    BasicMetadataValueEnum::IntValue(cmd_len),
                ];
                let call = self.builder.build_call(self.press_steal.clone(), &args, "steal").map_err(|e| format!("press_steal: {}", e))?;
                match call.try_as_basic_value() {
                    ValueKind::Basic(bv) => Ok(bv),
                    _ => Err("press_steal did not return a value".into()),
                }
            }
            Expr::ForeignCall { function, args, language } => {
                let func_ptr = self.string_ptr(function);
                let lang_ptr = self.string_ptr(language);
                let mut arg_ptrs = Vec::new();
                let mut arg_lens = Vec::new();
                for a in args {
                    let v = self.compile_expr(a)?;
                    let sv = self.coerce_struct(&v)?;
                    let tag = self.builder.build_extract_value(sv, 0, "ftag").unwrap();
                    let num = self.builder.build_extract_value(sv, 1, "fnum").unwrap();
                    let str_ptr = self.builder.build_extract_value(sv, 2, "fstr").unwrap();
                    let tag_iv = match tag { BasicValueEnum::IntValue(iv) => iv, _ => unreachable!() };
        let num_fv = match num { BasicValueEnum::FloatValue(fv) => fv, _ => unreachable!() };
        let str_ptr_pv = match str_ptr { BasicValueEnum::PointerValue(pv) => pv, _ => unreachable!() };
        let slot = self.ctx.const_struct(
                        &[
                            BasicValueEnum::IntValue(tag_iv),
                            BasicValueEnum::FloatValue(num_fv),
                            BasicValueEnum::PointerValue(str_ptr_pv),
                        ],
                        false,
                    );
                    let ptr = self.builder.build_alloca(self.val_type, "fa").unwrap();
                    self.builder.build_store(ptr, slot).unwrap();
                    let ptr_i8 = self.builder.build_bit_cast(ptr, self.i8_ptr, "fa_cast").unwrap();
                    let ptr_i8_pv = match ptr_i8 { BasicValueEnum::PointerValue(p) => p, _ => unreachable!() };
                    arg_ptrs.push(BasicMetadataValueEnum::PointerValue(ptr_i8_pv));
                    arg_lens.push(BasicMetadataValueEnum::IntValue(self.i64.const_int(1, false)));
                }
                let _func_len = self.i64.const_int(function.len() as u64, false);
                let total_args = self.i64.const_int(arg_ptrs.len() as u64, false);
                let args = vec![
                    BasicMetadataValueEnum::PointerValue(func_ptr),
                    BasicMetadataValueEnum::PointerValue(lang_ptr),
                    BasicMetadataValueEnum::PointerValue(self.i8_ptr.const_null()),
                    BasicMetadataValueEnum::IntValue(self.i64.const_int(0, false)),
                    BasicMetadataValueEnum::PointerValue(self.i8_ptr.const_null()),
                    BasicMetadataValueEnum::IntValue(self.i64.const_int(0, false)),
                    BasicMetadataValueEnum::IntValue(total_args),
                ];
                let call = self.builder.build_call(self.press_foreign.clone(), &args, "foreign").map_err(|e| format!("press_foreign: {}", e))?;
                match call.try_as_basic_value() {
                    ValueKind::Basic(bv) => Ok(bv),
                    _ => Err("press_foreign did not return a value".into()),
                }
            }
            Expr::BinaryOp { op, left, right } => self.compile_binary_op(op, left, right),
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
        let lsv = match lv { BasicValueEnum::StructValue(s) => s, _ => return Err("left operand is not a value".into()) };
        let rsv = match rv { BasicValueEnum::StructValue(s) => s, _ => return Err("right operand is not a value".into()) };
        let lf = match self.builder.build_extract_value(lsv, 1, "lnum").unwrap() { BasicValueEnum::FloatValue(f) => f, _ => unreachable!() };
        let rf = match self.builder.build_extract_value(rsv, 1, "rnum").unwrap() { BasicValueEnum::FloatValue(f) => f, _ => unreachable!() };

        let result = match op {
            BinOp::Add => self.builder.build_float_add(lf, rf, "add").unwrap(),
            BinOp::Sub => self.builder.build_float_sub(lf, rf, "sub").unwrap(),
            BinOp::Mul => self.builder.build_float_mul(lf, rf, "mul").unwrap(),
            BinOp::Div => self.builder.build_float_div(lf, rf, "div").unwrap(),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let cmp = match op {
                    BinOp::Eq => self.builder.build_float_compare(FloatPredicate::OEQ, lf, rf, "eq").unwrap(),
                    BinOp::Ne => self.builder.build_float_compare(FloatPredicate::ONE, lf, rf, "ne").unwrap(),
                    BinOp::Lt => self.builder.build_float_compare(FloatPredicate::OLT, lf, rf, "lt").unwrap(),
                    BinOp::Le => self.builder.build_float_compare(FloatPredicate::OLE, lf, rf, "le").unwrap(),
                    BinOp::Gt => self.builder.build_float_compare(FloatPredicate::OGT, lf, rf, "gt").unwrap(),
                    BinOp::Ge => self.builder.build_float_compare(FloatPredicate::OGE, lf, rf, "ge").unwrap(),
                    _ => unreachable!(),
                };
                return self.make_bool_from_i1(cmp);
            }
        };
        Ok(self.make_number(result).as_basic_value_enum())
    }

    fn make_number(&self, n: FloatValue<'ctx>) -> StructValue<'ctx> {
        self.make_val(self.i32.const_int(1, false), n)
    }

    fn make_bool_from_i1(&self, b: IntValue<'ctx>) -> Result<BasicValueEnum<'ctx>, String> {
        let one = self.f64.const_float(1.0);
        let zero = self.f64.const_float(0.0);
        let num = self.builder.build_select(b, one, zero, "bnum").map_err(|e| e.to_string())?;
        let num = match num { BasicValueEnum::FloatValue(f) => f, _ => unreachable!() };
        Ok(self.make_val(self.i32.const_int(3, false), num).as_basic_value_enum())
    }

    fn make_val(&self, tag: IntValue<'ctx>, num: FloatValue<'ctx>) -> StructValue<'ctx> {
        let agg = self.builder.build_insert_value(
            self.null_box(),
            tag.as_basic_value_enum(),
            0,
            "tag",
        ).unwrap();
        let agg = self.builder.build_insert_value(
            agg,
            num.as_basic_value_enum(),
            1,
            "num",
        ).unwrap();
        match agg { inkwell::values::AggregateValueEnum::StructValue(s) => s, _ => unreachable!() }
    }

    fn call_truthy(&self, val: &BasicValueEnum<'ctx>) -> Result<IntValue<'ctx>, String> {
        let call = self.builder.build_call(self.press_truthy.clone(), &[val.as_basic_value_enum().into()], "truthy").map_err(|e| format!("press_truthy: {}", e))?;
        match call.try_as_basic_value() {
            ValueKind::Basic(BasicValueEnum::IntValue(iv)) => Ok(iv),
            _ => Err("press_truthy did not return i1".into()),
        }
    }

    fn call_press_print(&self, val: &BasicValueEnum<'ctx>) -> Result<(), String> {
        let call = self.builder.build_call(self.press_print.clone(), &[val.as_basic_value_enum().into()], "print").map_err(|e| format!("press_print: {}", e))?;
        let _ = call.try_as_basic_value();
        Ok(())
    }

    fn coerce_struct(&self, v: &BasicValueEnum<'ctx>) -> Result<StructValue<'ctx>, String> {
        match *v {
            BasicValueEnum::StructValue(sv) => Ok(sv),
            _ => Err("expected struct value".into()),
        }
    }

    fn null_box(&self) -> StructValue<'ctx> {
        self.ctx.const_struct(&[
            BasicValueEnum::IntValue(self.i32.const_int(0, false)),
            BasicValueEnum::FloatValue(self.f64.const_float(0.0)),
            BasicValueEnum::PointerValue(self.i8_ptr.const_null()),
        ], false)
    }
    fn number_box(&self, n: f64) -> StructValue<'ctx> {
        self.ctx.const_struct(&[
            BasicValueEnum::IntValue(self.i32.const_int(1, false)),
            BasicValueEnum::FloatValue(self.f64.const_float(n)),
            BasicValueEnum::PointerValue(self.i8_ptr.const_null()),
        ], false)
    }
    fn bool_box(&self, b: bool) -> StructValue<'ctx> {
        self.ctx.const_struct(&[
            BasicValueEnum::IntValue(self.i32.const_int(3, false)),
            BasicValueEnum::FloatValue(self.f64.const_float(if b { 1.0 } else { 0.0 })),
            BasicValueEnum::PointerValue(self.i8_ptr.const_null()),
        ], false)
    }
    fn string_box(&mut self, s: &str) -> StructValue<'ctx> {
        let p = self.string_ptr(s);
        self.ctx.const_struct(&[
            BasicValueEnum::IntValue(self.i32.const_int(2, false)),
            BasicValueEnum::FloatValue(self.f64.const_float(0.0)),
            BasicValueEnum::PointerValue(p),
        ], false)
    }
    fn string_ptr(&mut self, s: &str) -> PointerValue<'ctx> {
        if let Some(g) = self.strings.get(s) { return g.as_pointer_value(); }
        let g = self.builder.build_global_string_ptr(s, &format!("str_{}", self.strings.len())).expect("build_global_string_ptr failed");
        self.strings.insert(s.to_string(), g);
        g.as_pointer_value()
    }

    fn build_press_print_body(&self) {
        let entry = self.ctx.append_basic_block(self.press_print.clone(), "entry");
        self.builder.position_at_end(entry);
        let arg = self.press_print.get_first_param().unwrap();
        let sv = match arg { BasicValueEnum::StructValue(sv) => sv, _ => unreachable!() };
        let tag = self.builder.build_extract_value(sv, 0, "tag").unwrap();
        let number = self.builder.build_extract_value(sv, 1, "num").unwrap();
        let str_ptr = self.builder.build_extract_value(sv, 2, "str").unwrap();
        let tag_int = match tag { BasicValueEnum::IntValue(iv) => iv, _ => unreachable!() };
        let number_float = match number { BasicValueEnum::FloatValue(fv) => fv, _ => unreachable!() };
        let str_ptr_p = match str_ptr { BasicValueEnum::PointerValue(pv) => pv, _ => unreachable!() };

        let null_blk = self.ctx.append_basic_block(self.press_print.clone(), "null");
        let num_blk = self.ctx.append_basic_block(self.press_print.clone(), "number");
        let str_blk = self.ctx.append_basic_block(self.press_print.clone(), "string");
        let bool_blk = self.ctx.append_basic_block(self.press_print.clone(), "bool");
        let merge = self.ctx.append_basic_block(self.press_print.clone(), "after");

        self.builder.build_switch(tag_int, null_blk, &[
            (self.i32.const_int(0, false), null_blk),
            (self.i32.const_int(1, false), num_blk),
            (self.i32.const_int(2, false), str_blk),
            (self.i32.const_int(3, false), bool_blk),
        ]).unwrap();

        self.builder.position_at_end(null_blk);
        self.emit_printf("Null\n");
        self.builder.build_unconditional_branch(merge).unwrap();

        self.builder.position_at_end(num_blk);
        let fmt = self.builder.build_global_string_ptr("Number(%.6g)\n", "pfn_fmt").expect("printf format");
        self.builder.build_call(
            self.printf.clone(),
            &[BasicMetadataValueEnum::PointerValue(fmt.as_pointer_value()), BasicMetadataValueEnum::FloatValue(number_float)],
            "pfn",
        ).unwrap();
        self.builder.build_unconditional_branch(merge).unwrap();

        self.builder.position_at_end(str_blk);
        let fmt2 = self.builder.build_global_string_ptr("String(\"%s\")\n", "pfs_fmt").expect("printf format");
        self.builder.build_call(
            self.printf.clone(),
            &[BasicMetadataValueEnum::PointerValue(fmt2.as_pointer_value()), BasicMetadataValueEnum::PointerValue(str_ptr_p)],
            "pfs",
        ).unwrap();
        self.builder.build_unconditional_branch(merge).unwrap();

        self.builder.position_at_end(bool_blk);
        let is_true = self.builder.build_float_compare(
            FloatPredicate::OEQ, number_float, self.f64.const_float(1.0), "is_true"
        ).unwrap();
        let bt = self.ctx.append_basic_block(self.press_print.clone(), "booltrue");
        let bf = self.ctx.append_basic_block(self.press_print.clone(), "boolfalse");
        self.builder.build_conditional_branch(is_true, bt, bf).unwrap();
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
        let entry = self.ctx.append_basic_block(self.press_truthy.clone(), "entry");
        self.builder.position_at_end(entry);
        let arg = self.press_truthy.get_first_param().unwrap();
        let sv = match arg { BasicValueEnum::StructValue(sv) => sv, _ => unreachable!() };
        let tag = self.builder.build_extract_value(sv, 0, "tag").unwrap();
        let number = self.builder.build_extract_value(sv, 1, "num").unwrap();
        let str_ptr = self.builder.build_extract_value(sv, 2, "str").unwrap();
        let tag_int = match tag { BasicValueEnum::IntValue(iv) => iv, _ => unreachable!() };
        let number_float = match number { BasicValueEnum::FloatValue(fv) => fv, _ => unreachable!() };
        let str_ptr_p = match str_ptr { BasicValueEnum::PointerValue(pv) => pv, _ => unreachable!() };

        let null_blk = self.ctx.append_basic_block(self.press_truthy.clone(), "null");
        let num_blk = self.ctx.append_basic_block(self.press_truthy.clone(), "num");
        let str_blk = self.ctx.append_basic_block(self.press_truthy.clone(), "str");
        let bool_blk = self.ctx.append_basic_block(self.press_truthy.clone(), "bool");
        let merge = self.ctx.append_basic_block(self.press_truthy.clone(), "merge");
        let bfalse = self.ctx.append_basic_block(self.press_truthy.clone(), "bfalse");

        self.builder.build_switch(tag_int, null_blk, &[
            (self.i32.const_int(0, false), null_blk),
            (self.i32.const_int(1, false), num_blk),
            (self.i32.const_int(2, false), str_blk),
            (self.i32.const_int(3, false), bool_blk),
        ]).unwrap();

        self.builder.position_at_end(null_blk);
        self.builder.build_return(Some(&self.i1.const_int(0, false).as_basic_value_enum())).unwrap();

        self.builder.position_at_end(num_blk);
        let nonzero = self.builder.build_float_compare(
            FloatPredicate::UNE, number_float, self.f64.const_float(0.0), "nonzero"
        ).unwrap();
        self.builder.build_conditional_branch(nonzero, merge, bfalse).unwrap();
        self.builder.position_at_end(bfalse);
        self.builder.build_return(Some(&self.i1.const_int(0, false).as_basic_value_enum())).unwrap();

        self.builder.position_at_end(str_blk);
        let str_is_null = self.builder.build_is_null(str_ptr_p, "strnull").unwrap();
        let snnull = self.ctx.append_basic_block(self.press_truthy.clone(), "strnull");
        let sload = self.ctx.append_basic_block(self.press_truthy.clone(), "sload");
        self.builder.build_conditional_branch(str_is_null, snnull, sload).unwrap();
        self.builder.position_at_end(snnull);
        self.builder.build_return(Some(&self.i1.const_int(0, false).as_basic_value_enum())).unwrap();
        self.builder.position_at_end(sload);
        let first_loaded = self.builder.build_load(self.i8.clone(), str_ptr_p, "firstbyte").unwrap();
        let first = match first_loaded { BasicValueEnum::IntValue(iv) => iv, _ => unreachable!() };
        let empty = self.builder.build_int_compare(
            IntPredicate::EQ, first, self.i8.const_int(0, false), "empty"
        ).unwrap();
        let sempty = self.ctx.append_basic_block(self.press_truthy.clone(), "sempty");
        self.builder.build_conditional_branch(empty, sempty, merge).unwrap();
        self.builder.position_at_end(sempty);
        self.builder.build_return(Some(&self.i1.const_int(0, false).as_basic_value_enum())).unwrap();

        self.builder.position_at_end(bool_blk);
        let is_true = self.builder.build_float_compare(
            FloatPredicate::OEQ, number_float, self.f64.const_float(1.0), "is_true"
        ).unwrap();
        self.builder.build_conditional_branch(is_true, merge, bfalse).unwrap();

        self.builder.position_at_end(merge);
        self.builder.build_return(Some(&self.i1.const_int(1, false).as_basic_value_enum())).unwrap();
    }

    fn build_press_steal_body(&self) {
        // `steal{}` is the install/record site only. The runtime integration path
        // for `func(args)@lang` is `press_foreign` below; `press_steal` does not
        // call into the installed library.
        let entry = self.ctx.append_basic_block(self.press_steal.clone(), "entry");
        self.builder.position_at_end(entry);
        let s = self.builder.build_global_string_ptr(
            "steal{} recorded (install-only; no runtime binding)", "steal_msg"
        ).expect("steal_msg");
        let box_struct = self.ctx.const_struct(
            &[
                BasicValueEnum::IntValue(self.i32.const_int(2, false)),
                BasicValueEnum::FloatValue(self.f64.const_float(0.0)),
                BasicValueEnum::PointerValue(s.as_pointer_value()),
            ],
            false,
        );
        self.builder.build_return(Some(&box_struct)).unwrap();
    }

    fn build_press_foreign_body(&self) {
        // The single integration point for `func(args)@lang`.
        // It is compiled into the binary; the interpreter no longer handles
        // foreign calls. For now this bridge is stubbed: it routes the call
        // through the installed library table and returns a stub result.
        let entry = self.ctx.append_basic_block(self.press_foreign.clone(), "entry");
        self.builder.position_at_end(entry);
        let func_ptr = self.press_foreign.get_first_param().unwrap();
        let lang_ptr = self.press_foreign.get_nth_param(1).unwrap();
        let _lib_ptr = self.press_foreign.get_nth_param(2).unwrap();
        let _lib_len = self.press_foreign.get_nth_param(3).unwrap();
        let _arg_data = self.press_foreign.get_nth_param(4).unwrap();
        let _arg_lens = self.press_foreign.get_nth_param(5).unwrap();
        let total_args = self.press_foreign.get_nth_param(6).unwrap();

        let func_ptr_p = match func_ptr { BasicValueEnum::PointerValue(p) => p, _ => unreachable!() };
        let lang_ptr_p = match lang_ptr { BasicValueEnum::PointerValue(p) => p, _ => unreachable!() };
        let total_args_iv = match total_args { BasicValueEnum::IntValue(iv) => iv, _ => unreachable!() };

        let msg = self.builder.build_global_string_ptr(
            "foreign call routed through press_foreign\n",
            "pf_msg"
        ).expect("pf_msg");
        self.builder.build_call(
            self.printf.clone(),
            &[BasicMetadataValueEnum::PointerValue(msg.as_pointer_value())],
            "pf_dump"
        ).unwrap();
        let fmt = self.builder.build_global_string_ptr(
            "function=%.256s language=%.64s args=%ld\n",
            "pf_fmt"
        ).expect("pf_fmt");
        self.builder.build_call(
            self.printf.clone(),
            &[
                BasicMetadataValueEnum::PointerValue(fmt.as_pointer_value()),
                BasicMetadataValueEnum::PointerValue(func_ptr_p),
                BasicMetadataValueEnum::PointerValue(lang_ptr_p),
                BasicMetadataValueEnum::IntValue(total_args_iv),
            ],
            "pf_call"
        ).unwrap();

        let tag = self.i32.const_int(2, false);
        let num = self.f64.const_float(0.0);
        let str_ptr = self.i8_ptr.const_null();
        let result = self.ctx.const_struct(
            &[
                BasicValueEnum::IntValue(tag),
                BasicValueEnum::FloatValue(num),
                BasicValueEnum::PointerValue(str_ptr),
            ],
            false,
        );
        self.builder.build_return(Some(&result)).unwrap();
    }

    fn build_press_println_body(&self) {
        let entry = self.ctx.append_basic_block(self.press_println.clone(), "entry");
        self.builder.position_at_end(entry);
        let arg = self.press_println.get_first_param().unwrap();
        // Print the value (reusing the same tagged dispatch as press_print).
        self.call_press_print(&arg).unwrap();
        // Print a newline so printed values are visually separated.
        self.emit_printf("\n");
        self.builder.build_return(None).unwrap();
    }

    fn emit_printf(&self, fmt: &str) {
        let s = self.builder.build_global_string_ptr(fmt, "pf").expect("printf format");
        self.builder.build_call(
            self.printf.clone(),
            &[BasicMetadataValueEnum::PointerValue(s.as_pointer_value())],
            "pf",
        ).unwrap();
    }
}
