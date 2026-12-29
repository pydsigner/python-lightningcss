use std::collections::HashSet;
use std::path::Path;

use pyo3::exceptions::{PyIOError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyAnyMethods;

use browserslist::Error as BrowserslistError;
use lightningcss::bundler::{BundleErrorKind, Bundler, FileProvider};
use lightningcss::stylesheet::{
    MinifyOptions, ParserFlags, ParserOptions, PrinterOptions, StyleSheet,
};
use lightningcss::targets::{Browsers, Targets};
use lightningcss::visitor::Visit;

mod ast_codec;
mod ast_lazy;
mod at_rule_parser;
mod visitor;

use at_rule_parser::{CustomAtRuleConfig, CustomAtRuleParser};

/// Processes provided CSS and returns as a string.
#[pyfunction]
#[pyo3(signature = (
    code,
    /,
    filename="",
    error_recovery=false,
    parser_flags=0,
    unused_symbols=None,
    browsers_list=None,
    minify=true,
    visitor=None,
    custom_at_rules=None,
))]
fn process_stylesheet<'py>(
    py: Python<'py>,
    code: &str,
    filename: &str,
    error_recovery: bool,
    parser_flags: u8,
    unused_symbols: Option<HashSet<String>>,
    browsers_list: Option<Vec<String>>,
    minify: bool,
    visitor: Option<Bound<'py, PyAny>>,
    custom_at_rules: Option<Bound<'py, PyAny>>,
) -> PyResult<String> {
    let targets = match mk_targets(browsers_list) {
        Ok(val) => val,
        Err(e) => {
            return Err(PyValueError::new_err(format!(
                "Validation of browsers_list failed: {}",
                e.to_string()
            )))
        }
    };

    let configs = parse_custom_at_rules(custom_at_rules)?;
    let (mut engine, _ctx) = visitor::resolve_visitor(py, visitor.as_ref())?;
    let parser_options = mk_parser_options(filename, error_recovery, parser_flags);

    let mut stylesheet = if configs.is_some() || engine.is_some() {
        let mut parser = CustomAtRuleParser {
            configs: configs.unwrap_or_default(),
        };
        match StyleSheet::parse_with(code, parser_options, &mut parser) {
            Ok(val) => val,
            Err(e) => {
                return Err(PyValueError::new_err(format!(
                    "Parsing stylesheet failed: {}",
                    e.to_string()
                )))
            }
        }
    } else {
        match StyleSheet::parse(code, parser_options) {
            Ok(val) => {
                return finish_default_stylesheet(val, unused_symbols, &targets, minify);
            }
            Err(e) => {
                return Err(PyValueError::new_err(format!(
                    "Parsing stylesheet failed: {}",
                    e.to_string()
                )))
            }
        }
    };

    if let Some(engine) = engine.as_mut() {
        stylesheet.visit(engine)?;
    }
    match stylesheet.minify(mk_minify_options(unused_symbols, &targets)) {
        Ok(_) => {}
        Err(e) => {
            return Err(PyValueError::new_err(format!(
                "Minifying stylesheet failed: {}",
                e.to_string()
            )));
        }
    }
    match stylesheet.to_css(mk_printer_options(&targets, minify)) {
        Ok(val) => Ok(val.code),
        Err(e) => Err(PyValueError::new_err(format!(
            "Printing stylesheet failed: {}",
            e.to_string()
        ))),
    }
}

fn finish_default_stylesheet(
    mut stylesheet: StyleSheet,
    unused_symbols: Option<HashSet<String>>,
    targets: &Targets,
    minify: bool,
) -> PyResult<String> {
    match stylesheet.minify(mk_minify_options(unused_symbols, targets)) {
        Ok(_) => {}
        Err(e) => {
            return Err(PyValueError::new_err(format!(
                "Minifying stylesheet failed: {}",
                e.to_string()
            )));
        }
    }
    match stylesheet.to_css(mk_printer_options(targets, minify)) {
        Ok(val) => Ok(val.code),
        Err(e) => Err(PyValueError::new_err(format!(
            "Printing stylesheet failed: {}",
            e.to_string()
        ))),
    }
}

fn parse_custom_at_rules(
    custom_at_rules: Option<Bound<'_, PyAny>>,
) -> PyResult<Option<std::collections::HashMap<String, CustomAtRuleConfig>>> {
    match custom_at_rules {
        Some(value) if !value.is_none() => pythonize::depythonize(&value)
            .map(Some)
            .map_err(|e| PyValueError::new_err(format!("Invalid custom_at_rules: {e}"))),
        _ => Ok(None),
    }
}

/// Calculates parser_flags for process_stylesheet().
#[pyfunction]
#[pyo3(signature = (nesting=false, custom_media=false, deep_selector_combinator=false))]
fn calc_parser_flags(nesting: bool, custom_media: bool, deep_selector_combinator: bool) -> u8 {
    let mut flags = 0;
    if nesting {
        flags |= 1 << 0;
    }
    if custom_media {
        flags |= 1 << 1;
    }
    if deep_selector_combinator {
        flags |= 1 << 2;
    }
    return flags;
}

fn mk_parser_options<'o, 'i>(
    filename: &'o str,
    error_recovery: bool,
    parser_flags: u8,
) -> ParserOptions<'o, 'i> {
    return ParserOptions {
        filename: filename.into(),
        error_recovery: error_recovery,
        flags: ParserFlags::from_bits_truncate(parser_flags),
        ..Default::default()
    };
}

fn mk_targets(browsers_list: Option<Vec<String>>) -> Result<Targets, BrowserslistError> {
    match browsers_list {
        Some(bl) if !bl.is_empty() => Browsers::from_browserslist(bl).map(Targets::from),
        _ => Ok(Targets::default()),
    }
}

fn mk_minify_options(unused_symbols: Option<HashSet<String>>, targets: &Targets) -> MinifyOptions {
    let mut options = MinifyOptions {
        targets: *targets,
        ..Default::default()
    };
    match unused_symbols {
        Some(val) => {
            options.unused_symbols = val;
        }
        None => {}
    }
    return options;
}

fn mk_printer_options<'a>(targets: &Targets, minify: bool) -> PrinterOptions<'a> {
    return PrinterOptions {
        minify: minify,
        targets: *targets,
        ..PrinterOptions::default()
    };
}

/// Bundles a CSS file and returns as a string.
#[pyfunction]
#[pyo3(signature = (
    path,
    /,
    error_recovery=false,
    parser_flags=0,
    unused_symbols=None,
    browsers_list=None,
    minify=true,
    visitor=None,
    custom_at_rules=None,
))]
fn bundle_css<'py>(
    py: Python<'py>,
    path: &str,
    error_recovery: bool,
    parser_flags: u8,
    unused_symbols: Option<HashSet<String>>,
    browsers_list: Option<Vec<String>>,
    minify: bool,
    visitor: Option<Bound<'py, PyAny>>,
    custom_at_rules: Option<Bound<'py, PyAny>>,
) -> PyResult<String> {
    let fs = FileProvider::new();
    let configs = parse_custom_at_rules(custom_at_rules)?;
    let (mut engine, _ctx) = visitor::resolve_visitor(py, visitor.as_ref())?;
    let parser_options = ParserOptions {
        error_recovery: error_recovery,
        flags: ParserFlags::from_bits_truncate(parser_flags),
        ..Default::default()
    };

    let targets = match mk_targets(browsers_list) {
        Ok(val) => val,
        Err(e) => {
            return Err(PyValueError::new_err(format!(
                "browsers_list failed validation: {}",
                e.to_string()
            )))
        }
    };

    if configs.is_some() || engine.is_some() {
        let mut parser = CustomAtRuleParser {
            configs: configs.unwrap_or_default(),
        };
        let mut bundler = Bundler::new_with_at_rule_parser(&fs, None, parser_options, &mut parser);
        let mut stylesheet = match bundler.bundle(Path::new(&path)) {
            Ok(s) => s,
            Err(e) => return bundle_error(e),
        };
        if let Some(engine) = engine.as_mut() {
            stylesheet.visit(engine)?;
        }
        finish_custom_stylesheet(stylesheet, unused_symbols, &targets, minify)
    } else {
        let mut bundler = Bundler::new(&fs, None, parser_options);
        let stylesheet = match bundler.bundle(Path::new(&path)) {
            Ok(s) => s,
            Err(e) => return bundle_error(e),
        };
        finish_default_stylesheet(stylesheet, unused_symbols, &targets, minify)
    }
}

fn bundle_error<E: std::error::Error>(
    e: lightningcss::error::Error<BundleErrorKind<E>>,
) -> PyResult<String> {
    let message = e.to_string();
    match e.kind {
        BundleErrorKind::ResolverError(_) => {
            Err(PyIOError::new_err(format!("Bundling failed: {}", message)))
        }
        _ => Err(PyValueError::new_err(format!("Bundling failed: {}", message))),
    }
}

fn finish_custom_stylesheet(
    mut stylesheet: StyleSheet<at_rule_parser::AtRule>,
    unused_symbols: Option<HashSet<String>>,
    targets: &Targets,
    minify: bool,
) -> PyResult<String> {
    match stylesheet.minify(mk_minify_options(unused_symbols, targets)) {
        Ok(_) => {}
        Err(e) => {
            return Err(PyValueError::new_err(format!(
                "Minifying stylesheet failed: {}",
                e.to_string()
            )));
        }
    }
    match stylesheet.to_css(mk_printer_options(targets, minify)) {
        Ok(val) => Ok(val.code),
        Err(e) => Err(PyValueError::new_err(format!(
            "Printing stylesheet failed: {}",
            e.to_string()
        ))),
    }
}

/// A python wrapper for core functionality of lightningcss.
#[pymodule(name = "lightningcss")]
mod py_lightningcss {
    #[pymodule_export]
    use super::calc_parser_flags;
    #[pymodule_export]
    use super::process_stylesheet;
    #[pymodule_export]
    use super::bundle_css;
    #[pymodule_export]
    use super::visitor::compose_visitors;

    #[pymodule_export(name = "Visitor")]
    use super::visitor::PyVisitorBase;
    #[pymodule_export(name = "VisitorContext")]
    use super::visitor::PyVisitorContext;

    #[pymodule_init]
    fn init(m: &pyo3::Bound<'_, pyo3::types::PyModule>) -> pyo3::PyResult<()> {
        use pyo3::types::{PyAnyMethods, PyModuleMethods};
        let ast = super::visitor::init_ast_nodes(m.py())?;
        for name in ["AstNode", "Scalar", "Raw", "Url", "Property", "Node"] {
            m.add(name, ast.getattr(name)?)?;
        }
        m.add_class::<super::ast_lazy::LazyAst>()?;
        Ok(())
    }
}
