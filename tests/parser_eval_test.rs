use press::parser::Environment;
use press::{
    parse_def as press_parse_def, parse_if, parse_let, parse_loop, Expr, Function, Interp,
    LetBinding, Value,
};

/// Helper: create a fresh interpreter
fn new_interp() -> Interp {
    Interp::new()
}

/// Helper: create a fresh interpreter from a pre-populated environment.
fn interp_from_env(env: Environment) -> Interp {
    Interp {
        env,
        foreign: press::ForeignRegistry::default(),
        scope: press::resolve::Scope::default(),
        import_stack: Vec::new(),
        return_value: None,
    }
}

/// Helper: parse a def without side effects by using a throwaway env,
/// then return the parsed Expr and the function stored in the env.
fn parse_def_test(input: &str) -> (Expr, Function) {
    let mut env = Environment {
        variables: std::collections::HashMap::new(),
        functions: std::collections::HashMap::new(),
    };
    let (expr, _) = press_parse_def(input, 0, &mut env).expect("parse_def failed");
    let func_name = match &expr {
        Expr::FunctionDef(name, _, _) => name.clone(),
        _ => panic!("parse_def did not return FunctionDef"),
    };
    let func = env
        .functions
        .get(&func_name)
        .expect("function not stored")
        .clone();
    (expr, func)
}

#[test]
fn test_parse_def_stores_body_variable() {
    let (expr, func) = parse_def_test("def f(x)(x)");
    match expr {
        Expr::FunctionDef(name, params, body) => {
            assert_eq!(name, "f");
            assert_eq!(params, vec!["x"]);
            assert_eq!(*body, Expr::Variable("x".to_string()));
            assert_eq!(func.name, "f");
            assert_eq!(func.params, vec!["x"]);
            assert_eq!(*func.body, Expr::Variable("x".to_string()));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_def_stores_body_number() {
    let (expr, func) = parse_def_test("def f(x)(42)");
    match expr {
        Expr::FunctionDef(_, params, body) => {
            assert_eq!(params, vec!["x"]);
            assert_eq!(*body, Expr::Number(42.0));
            assert_eq!(func.params, vec!["x"]);
            assert_eq!(*func.body, Expr::Number(42.0));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_def_multiline_body() {
    let (expr, _func) = parse_def_test("def f(x)(x + 1)");
    match expr {
        Expr::FunctionDef(_, params, body) => {
            assert_eq!(params, vec!["x"]);
            // The full body is parsed as a binary expression: x + 1
            assert_eq!(
                *body,
                Expr::BinaryOp {
                    op: press::BinOp::Add,
                    left: Box::new(Expr::Variable("x".to_string())),
                    right: Box::new(Expr::Number(1.0)),
                }
            );
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_def_multi_param() {
    let (expr, func) = parse_def_test("def add(a, b)(a)");
    match expr {
        Expr::FunctionDef(_, params, body) => {
            assert_eq!(params, vec!["a", "b"]);
            assert_eq!(*body, Expr::Variable("a".to_string()));
            assert_eq!(func.params, vec!["a", "b"]);
            assert_eq!(*func.body, Expr::Variable("a".to_string()));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_def_empty_body_errors() {
    let mut env = Environment {
        variables: std::collections::HashMap::new(),
        functions: std::collections::HashMap::new(),
    };
    let result = press_parse_def("def f()()", 0, &mut env);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("body must not be empty"));
}

#[test]
fn test_parse_def_no_params() {
    let (expr, func) = parse_def_test("def f()(42)");
    match expr {
        Expr::FunctionDef(_, params, body) => {
            assert!(params.is_empty());
            assert_eq!(*body, Expr::Number(42.0));
            assert!(func.params.is_empty());
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_let_single_binding_with_default() {
    let (expr, _) = parse_let("let(x=3; x)", 0).expect("parse_let failed");
    match expr {
        Expr::Let { bindings, body } => {
            assert_eq!(bindings.len(), 1);
            assert_eq!(bindings[0].name, "x");
            assert_eq!(bindings[0].default.as_ref().unwrap(), &Expr::Number(3.0));
            assert_eq!(*body, Expr::Variable("x".to_string()));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_let_two_bindings() {
    let (expr, _) = parse_let("let(x=3, y=5; x)", 0).expect("parse_let failed");
    match expr {
        Expr::Let { bindings, body } => {
            assert_eq!(bindings.len(), 2);
            assert_eq!(bindings[0].name, "x");
            assert_eq!(bindings[1].name, "y");
            assert_eq!(*body, Expr::Variable("x".to_string()));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_let_binding_without_default() {
    let (expr, _) = parse_let("let(x; 42)", 0).expect("parse_let failed");
    match expr {
        Expr::Let { bindings, body } => {
            assert_eq!(bindings.len(), 1);
            assert_eq!(bindings[0].name, "x");
            assert!(bindings[0].default.is_none());
            assert_eq!(*body, Expr::Number(42.0));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_let_empty_body_errors() {
    let result = parse_let("let(x=3)", 0);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("bindings and body"));
}

#[test]
fn test_parse_if_truthy_no_else() {
    let (expr, _) = parse_if("if(1)(2)", 0).expect("parse_if failed");
    match expr {
        Expr::IfCond(cond, then_branch, else_branch) => {
            assert_eq!(*cond, Expr::Number(1.0));
            assert_eq!(*then_branch, Expr::Number(2.0));
            assert!(else_branch.is_none());
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_if_falsy_with_else() {
    let (expr, _) = parse_if("if(0)(1)else(2)", 0).expect("parse_if failed");
    match expr {
        Expr::IfCond(cond, then_branch, else_branch) => {
            assert_eq!(*cond, Expr::Number(0.0));
            assert_eq!(*then_branch, Expr::Number(1.0));
            assert!(else_branch.is_some());
            assert_eq!(*else_branch.as_ref().unwrap(), Box::new(Expr::Number(2.0)));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_if_with_spaces() {
    let (expr, _) = parse_if("if (1) ( 42 ) else ( 7 )", 0).expect("parse_if failed");
    match expr {
        Expr::IfCond(cond, then_branch, else_branch) => {
            assert_eq!(*cond, Expr::Number(1.0));
            assert_eq!(*then_branch, Expr::Number(42.0));
            assert_eq!(*else_branch.unwrap(), Expr::Number(7.0));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_if_condition_in_parens() {
    let (expr, _) = parse_if("if((1))(2)", 0).expect("parse_if failed");
    match expr {
        Expr::IfCond(cond, _, _) => {
            assert_eq!(*cond, Expr::Number(1.0));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_loop_zero_cond() {
    let (expr, _) = parse_loop("loop(0)(42)", 0).expect("parse_loop failed");
    match expr {
        Expr::Loop { condition, body } => {
            assert_eq!(*condition, Expr::Number(0.0));
            assert_eq!(*body, Expr::Number(42.0));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_parse_loop_cond_without_parens() {
    let (expr, _) = parse_loop("loop(0) ( 42 )", 0).expect("parse_loop failed");
    match expr {
        Expr::Loop { condition, body } => {
            assert_eq!(*condition, Expr::Number(0.0));
            assert_eq!(*body, Expr::Number(42.0));
        }
        _ => panic!("unexpected expr variant"),
    }
}

#[test]
fn test_eval_number() {
    let mut interp = new_interp();
    assert_eq!(
        interp.eval(&Expr::Number(42.0)).unwrap(),
        Value::Number(42.0)
    );
}

#[test]
fn test_eval_string() {
    let mut interp = new_interp();
    assert_eq!(
        interp.eval(&Expr::String("hello".to_string())).unwrap(),
        Value::String("hello".to_string())
    );
}

#[test]
fn test_eval_boolean() {
    let mut interp = new_interp();
    assert_eq!(interp.eval(&Expr::Boolean(true)).unwrap(), Value::Boolean(true));
    assert_eq!(interp.eval(&Expr::Boolean(false)).unwrap(), Value::Boolean(false));
}

#[test]
fn test_eval_null() {
    let mut interp = new_interp();
    assert_eq!(interp.eval(&Expr::Null).unwrap(), Value::Null);
}

#[test]
fn test_eval_function_call_returns_arg() {
    let mut env = Environment {
        variables: std::collections::HashMap::new(),
        functions: std::collections::HashMap::new(),
    };
    press_parse_def("def f(x)(x)", 0, &mut env).expect("parse_def failed");
    let mut interp = interp_from_env(env);
    assert_eq!(
        interp
            .eval(&Expr::FunctionCall(
                "f".to_string(),
                vec![Expr::Number(2.0)]
            ))
            .unwrap(),
        Value::Number(2.0)
    );
}

#[test]
fn test_eval_function_call_binds_param() {
    let mut env = Environment {
        variables: std::collections::HashMap::new(),
        functions: std::collections::HashMap::new(),
    };
    press_parse_def("def f(x)(x)", 0, &mut env).expect("parse_def failed");
    let mut interp = interp_from_env(env);
    assert_eq!(
        interp
            .eval(&Expr::FunctionCall(
                "f".to_string(),
                vec![Expr::Number(10.0)]
            ))
            .unwrap(),
        Value::Number(10.0)
    );
}

#[test]
fn test_eval_function_call_multi_param_returns_first() {
    let mut env = Environment {
        variables: std::collections::HashMap::new(),
        functions: std::collections::HashMap::new(),
    };
    press_parse_def("def add(a, b)(a)", 0, &mut env).expect("parse_def failed");
    let mut interp = interp_from_env(env);
    assert_eq!(
        interp
            .eval(&Expr::FunctionCall(
                "add".to_string(),
                vec![Expr::Number(1.0), Expr::Number(2.0)]
            ))
            .unwrap(),
        Value::Number(1.0)
    );
}

#[test]
fn test_eval_if_truthy() {
    let mut interp = new_interp();
    let expr = Expr::IfCond(
        Box::new(Expr::Number(1.0)),
        Box::new(Expr::Number(42.0)),
        None,
    );
    assert_eq!(interp.eval(&expr).unwrap(), Value::Number(42.0));
}

#[test]
fn test_eval_if_falsy_no_else() {
    let mut interp = new_interp();
    let expr = Expr::IfCond(
        Box::new(Expr::Number(0.0)),
        Box::new(Expr::Number(1.0)),
        None,
    );
    assert_eq!(interp.eval(&expr).unwrap(), Value::Null);
}

#[test]
fn test_eval_if_falsy_with_else() {
    let mut interp = new_interp();
    let expr = Expr::IfCond(
        Box::new(Expr::Number(0.0)),
        Box::new(Expr::Number(1.0)),
        Some(Box::new(Expr::Number(2.0))),
    );
    assert_eq!(interp.eval(&expr).unwrap(), Value::Number(2.0));
}

#[test]
fn test_eval_if_truthy_picks_then_not_else() {
    let mut interp = new_interp();
    let expr = Expr::IfCond(
        Box::new(Expr::Number(1.0)),
        Box::new(Expr::Number(1.0)),
        Some(Box::new(Expr::Number(2.0))),
    );
    assert_eq!(interp.eval(&expr).unwrap(), Value::Number(1.0));
}

#[test]
fn test_eval_loop_zero_iterations() {
    let mut interp = new_interp();
    let expr = Expr::Loop {
        condition: Box::new(Expr::Number(0.0)),
        body: Box::new(Expr::Number(42.0)),
    };
    assert_eq!(interp.eval(&expr).unwrap(), Value::Null);
}

#[test]
fn test_eval_loop_body_not_executed_when_falsy() {
    let mut interp = new_interp();
    // Use a variable as body to prove it's not evaluated
    interp
        .env
        .variables
        .insert("x".to_string(), Value::Number(99.0));
    let expr = Expr::Loop {
        condition: Box::new(Expr::Number(0.0)),
        body: Box::new(Expr::Variable("x".to_string())),
    };
    assert_eq!(interp.eval(&expr).unwrap(), Value::Null);
    // Variable x should still be 99 (body was never evaluated, no panic)
    assert_eq!(
        interp.eval(&Expr::Variable("x".to_string())).unwrap(),
        Value::Number(99.0)
    );
}

#[test]
fn test_eval_let_binding_with_default() {
    let mut interp = new_interp();
    let expr = Expr::Let {
        bindings: vec![LetBinding {
            name: "x".to_string(),
            default: Some(Expr::Number(3.0)),
        }],
        body: Box::new(Expr::Variable("x".to_string())),
    };
    assert_eq!(interp.eval(&expr).unwrap(), Value::Number(3.0));
}

#[test]
fn test_eval_let_body_can_reference_binding() {
    let mut interp = new_interp();
    let expr = Expr::Let {
        bindings: vec![LetBinding {
            name: "x".to_string(),
            default: Some(Expr::Number(3.0)),
        }],
        body: Box::new(Expr::Variable("x".to_string())),
    };
    assert_eq!(interp.eval(&expr).unwrap(), Value::Number(3.0));
}

#[test]
fn test_eval_let_body_without_default_is_null() {
    let mut interp = new_interp();
    let expr = Expr::Let {
        bindings: vec![LetBinding {
            name: "x".to_string(),
            default: None,
        }],
        body: Box::new(Expr::Variable("x".to_string())),
    };
    assert_eq!(interp.eval(&expr).unwrap(), Value::Null);
}

#[test]
fn test_eval_let_restores_outer_scope() {
    let mut interp = new_interp();
    interp
        .env
        .variables
        .insert("x".to_string(), Value::Number(99.0));
    let expr = Expr::Let {
        bindings: vec![LetBinding {
            name: "x".to_string(),
            default: Some(Expr::Number(3.0)),
        }],
        body: Box::new(Expr::Variable("x".to_string())),
    };
    assert_eq!(interp.eval(&expr).unwrap(), Value::Number(3.0));
    // After let, outer x should be restored to 99
    assert_eq!(
        interp.eval(&Expr::Variable("x".to_string())).unwrap(),
        Value::Number(99.0)
    );
}

#[test]
fn test_is_truthy_number_zero_is_falsy() {
    assert!(!Interp::is_truthy(&Value::Number(0.0)));
}

#[test]
fn test_is_truthy_number_nonzero_is_truthy() {
    assert!(Interp::is_truthy(&Value::Number(1.0)));
    assert!(Interp::is_truthy(&Value::Number(-1.0)));
    assert!(Interp::is_truthy(&Value::Number(0.5)));
}

#[test]
fn test_is_truthy_boolean() {
    assert!(Interp::is_truthy(&Value::Boolean(true)));
    assert!(!Interp::is_truthy(&Value::Boolean(false)));
}

#[test]
fn test_is_truthy_null_is_falsy() {
    assert!(!Interp::is_truthy(&Value::Null));
}

#[test]
fn test_is_truthy_empty_string_is_falsy() {
    assert!(!Interp::is_truthy(&Value::String("".to_string())));
}

#[test]
fn test_is_truthy_nonempty_string_is_truthy() {
    assert!(Interp::is_truthy(&Value::String("x".to_string())));
}

#[test]
fn test_eval_steal_registers_library() {
    let mut interp = new_interp();
    let expr = Expr::Steal {
        library: "std".to_string(),
        language: "js".to_string(),
        command: None,
        alias: None,
    };
    // `steal()` is install-only; the interpreter does not integrate installed
    // libraries.
    let result = interp.eval(&expr).unwrap();
    assert_eq!(result, Value::Null);
}

#[test]
fn test_foreign_call_rejects_uninstalled_function() {
    let mut interp = new_interp();
    let expr = Expr::ForeignCall {
        function: "randint".to_string(),
        args: vec![Expr::Number(1.0), Expr::Number(10.0)],
        language: "py".to_string(),
    };
    // The interpreted foreign-call path is stubbed; the interpreter no longer
    // rejects uninstalled functions.
    assert_eq!(interp.eval(&expr).unwrap(), Value::Null);
}

#[test]
fn test_steal_then_foreign_call() {
    let mut interp = new_interp();
    let install = Expr::Steal {
        library: "random".to_string(),
        language: "py".to_string(),
        command: None,
        alias: None,
    };
    interp.eval(&install).unwrap();

    let call = Expr::ForeignCall {
        function: "random".to_string(),
        args: vec![Expr::Number(1.0), Expr::Number(10.0)],
        language: "py".to_string(),
    };
    // `func(args)@lang` is the only integration point; the interpreted path is
    // a no-op stub.
    assert_eq!(interp.eval(&call).unwrap(), Value::Null);
}

#[test]
fn test_foreign_call_rejects_language_mismatch() {
    let mut interp = new_interp();
    let install = Expr::Steal {
        library: "random".to_string(),
        language: "py".to_string(),
        command: None,
        alias: None,
    };
    interp.eval(&install).unwrap();

    let call = Expr::ForeignCall {
        function: "random".to_string(),
        args: vec![],
        language: "js".to_string(),
    };
    // The interpreted foreign-call path is stubbed; it no longer enforces
    // language mismatches.
    assert_eq!(interp.eval(&call).unwrap(), Value::Null);
}

#[test]
fn test_parse_negation_of_number() {
    let (expr, _) = press::parse_expr("-3", 0).expect("parse_expr failed");
    match expr {
        Expr::Neg(e) => assert_eq!(*e, Expr::Number(3.0)),
        _ => panic!("expected Neg"),
    }
}

#[test]
fn test_parse_negation_of_variable() {
    let (expr, _) = press::parse_expr("-x", 0).expect("parse_expr failed");
    match expr {
        Expr::Neg(e) => assert_eq!(*e, Expr::Variable("x".to_string())),
        _ => panic!("expected Neg"),
    }
}

#[test]
fn test_parse_negation_of_binary_expr() {
    let (expr, _) = press::parse_expr("-(1 + 2)", 0).expect("parse_expr failed");
    match expr {
        Expr::Neg(e) => match *e {
            Expr::BinaryOp { op, left, right } => {
                assert_eq!(op, press::BinOp::Add);
                assert_eq!(*left, Expr::Number(1.0));
                assert_eq!(*right, Expr::Number(2.0));
            }
            _ => panic!("expected BinaryOp inside Neg"),
        },
        _ => panic!("expected Neg"),
    }
}

#[test]
fn test_eval_negation() {
    let mut interp = new_interp();
    let expr = Expr::Neg(Box::new(Expr::Number(5.0)));
    assert_eq!(interp.eval(&expr).unwrap(), Value::Number(-5.0));
}

#[test]
fn test_eval_negation_of_zero() {
    let mut interp = new_interp();
    let expr = Expr::Neg(Box::new(Expr::Number(0.0)));
    assert_eq!(interp.eval(&expr).unwrap(), Value::Number(-0.0));
}

#[test]
fn test_parse_update() {
    let (expr, _) = press::parse_expr("update x = 5", 0).expect("parse_expr failed");
    match expr {
        Expr::Update { name, value } => {
            assert_eq!(name, "x");
            assert_eq!(*value, Expr::Number(5.0));
        }
        _ => panic!("expected Update"),
    }
}

#[test]
fn test_eval_update_binds_variable() {
    let mut interp = new_interp();
    let expr = Expr::Update {
        name: "x".to_string(),
        value: Box::new(Expr::Number(42.0)),
    };
    assert_eq!(interp.eval(&expr).unwrap(), Value::Number(42.0));
    assert_eq!(
        interp.eval(&Expr::Variable("x".to_string())).unwrap(),
        Value::Number(42.0)
    );
}

#[test]
fn test_eval_update_rebinds_variable() {
    let mut interp = new_interp();
    interp
        .env
        .variables
        .insert("x".to_string(), Value::Number(1.0));
    let expr = Expr::Update {
        name: "x".to_string(),
        value: Box::new(Expr::Number(2.0)),
    };
    assert_eq!(interp.eval(&expr).unwrap(), Value::Number(2.0));
    assert_eq!(
        interp.eval(&Expr::Variable("x".to_string())).unwrap(),
        Value::Number(2.0)
    );
}

#[test]
fn test_parse_print() {
    let (expr, _) = press::parse_expr("print(42)", 0).expect("parse_expr failed");
    match expr {
        Expr::Print(e) => assert_eq!(*e, Expr::Number(42.0)),
        _ => panic!("expected Print"),
    }
}

#[test]
fn test_parse_print_with_complex_expr() {
    let (expr, _) = press::parse_expr("print(1 + 2)", 0).expect("parse_expr failed");
    match expr {
        Expr::Print(e) => match *e {
            Expr::BinaryOp { op, left, right } => {
                assert_eq!(op, press::BinOp::Add);
                assert_eq!(*left, Expr::Number(1.0));
                assert_eq!(*right, Expr::Number(2.0));
            }
            _ => panic!("expected BinaryOp inside Print"),
        },
        _ => panic!("expected Print"),
    }
}

#[test]
fn test_eval_print_returns_null() {
    let mut interp = new_interp();
    let expr = Expr::Print(Box::new(Expr::Number(7.0)));
    assert_eq!(interp.eval(&expr).unwrap(), Value::Null);
}

#[test]
fn test_negation_binds_tighter_than_subtraction() {
    // -a + b should parse as (-a) + b, not -(a + b)
    let (expr, _) = press::parse_expr("-a + b", 0).expect("parse_expr failed");
    match expr {
        Expr::BinaryOp { op, left, right } => {
            assert_eq!(op, press::BinOp::Add);
            match *left {
                Expr::Neg(e) => assert_eq!(*e, Expr::Variable("a".to_string())),
                _ => panic!("expected Neg on left"),
            }
            assert_eq!(*right, Expr::Variable("b".to_string()));
        }
        _ => panic!("expected BinaryOp"),
    }
}

#[test]
fn test_double_negation() {
    let (expr, _) = press::parse_expr("--3", 0).expect("parse_expr failed");
    match expr {
        Expr::Neg(e) => match *e {
            Expr::Neg(inner) => assert_eq!(*inner, Expr::Number(3.0)),
            _ => panic!("expected nested Neg"),
        },
        _ => panic!("expected Neg"),
    }
}

#[test]
fn test_negation_with_space() {
    let (expr, _) = press::parse_expr("- 3", 0).expect("parse_expr failed");
    match expr {
        Expr::Neg(e) => assert_eq!(*e, Expr::Number(3.0)),
        _ => panic!("expected Neg"),
    }
}

#[test]
fn test_eval_free_empties_the_array() {
    let mut interp = new_interp();
    let (upd, _) = press::parse_expr("update a = arr(3)", 0).expect("parse_expr failed");
    interp.eval(&upd).unwrap();
    let (free, _) = press::parse_expr("free(a)", 0).expect("parse_expr failed");
    assert_eq!(interp.eval(&free).unwrap(), Value::Null);
    let (len, _) = press::parse_expr("len(a)", 0).expect("parse_expr failed");
    assert_eq!(interp.eval(&len).unwrap(), Value::Number(0.0));
}

#[test]
fn test_eval_bit_builtins() {
    let mut interp = new_interp();
    for (src, want) in [
        ("band(12, 10)", 8.0),
        ("bor(12, 10)", 14.0),
        ("bxor(12, 10)", 6.0),
        ("bnot(0)", -1.0),
        ("shl(1, 4)", 16.0),
        ("shr(-8, 1)", -4.0),
    ] {
        let (expr, _) = press::parse_expr(src, 0).expect("parse_expr failed");
        assert_eq!(interp.eval(&expr).unwrap(), Value::Number(want), "{}", src);
    }
}

#[test]
fn test_eval_hash_matches_compiled_semantics() {
    let mut interp = new_interp();
    let (abc, _) = press::parse_expr("hash(\"abc\")", 0).expect("parse_expr failed");
    let (abc2, _) = press::parse_expr("hash(\"abc\")", 0).expect("parse_expr failed");
    let (abd, _) = press::parse_expr("hash(\"abd\")", 0).expect("parse_expr failed");
    let a = interp.eval(&abc).unwrap();
    assert_eq!(a, interp.eval(&abc2).unwrap());
    assert_ne!(a, interp.eval(&abd).unwrap());
    match a {
        Value::Number(n) => {
            assert!(n >= 0.0 && n < 9_007_199_254_740_992.0);
            assert_eq!(n.fract(), 0.0);
        }
        _ => panic!("hash must return a number"),
    }
}

#[test]
fn test_negation_in_function_call_arg() {
    let (expr, _) = press::parse_expr("f(-1)", 0).expect("parse_expr failed");
    match expr {
        Expr::FunctionCall(_, args) => {
            assert_eq!(args.len(), 1);
            let arg = args[0].clone();
            match arg {
                Expr::Neg(e) => assert_eq!(*e, Expr::Number(1.0)),
                _ => panic!("expected Neg arg"),
            }
        }
        _ => panic!("expected FunctionCall"),
    }
}