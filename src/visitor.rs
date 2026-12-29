use std::ffi::CString;
use std::mem::{forget, size_of};
use std::ops::{Index, IndexMut};
use lightningcss::declaration::DeclarationBlock;
use lightningcss::media_query::{MediaFeatureValue, MediaList, MediaQuery};
use lightningcss::properties::custom::{
    Token, TokenList, TokenOrValue,
};
use lightningcss::properties::Property;
use lightningcss::rules::supports::SupportsCondition;
use lightningcss::rules::{CssRule, CssRuleList};
use lightningcss::selector::{Selector, SelectorList};
use lightningcss::stylesheet::{ParserOptions, StyleSheet};
use lightningcss::traits::{IntoOwned, ParseWithOptions};
use lightningcss::values::angle::Angle;
use lightningcss::values::color::CssColor;
use lightningcss::values::ident::{CustomIdent, DashedIdent, Ident};
use lightningcss::values::image::Image;
use lightningcss::values::length::{Length, LengthValue};
use lightningcss::values::ratio::Ratio;
use lightningcss::values::resolution::Resolution;
use lightningcss::values::time::Time;
use lightningcss::values::url::Url;
use lightningcss::visitor::{Visit, VisitTypes, Visitor};
use pyo3::exceptions::{PyAttributeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyTuple};
use pythonize::depythonize;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::at_rule_parser::AtRule;

pub fn init_ast_nodes(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let code = CString::new(include_str!("ast_nodes.py"))
        .map_err(|_| PyValueError::new_err("ast_nodes.py contains a NUL byte"))?;
    let module = PyModule::from_code(py, code.as_c_str(), c"ast_nodes.py", c"lightningcss._ast")?;
    crate::ast_codec::init(&module)?;
    Ok(module)
}

#[pyclass(name = "Visitor", subclass, module = "lightningcss")]
pub struct PyVisitorBase;

#[pymethods]
impl PyVisitorBase {
    #[new]
    fn new() -> Self {
        Self
    }
}

#[pyclass(name = "VisitorContext", module = "lightningcss")]
pub struct PyVisitorContext {
    dependencies: Vec<Py<PyAny>>,
    #[pyo3(get, set)]
    visitor: Option<Py<PyAny>>,
}

#[pymethods]
impl PyVisitorContext {
    #[new]
    #[pyo3(signature = (visitor=None))]
    fn new(visitor: Option<Py<PyAny>>) -> Self {
        Self {
            dependencies: Vec::new(),
            visitor,
        }
    }

    fn add_dependency(&mut self, py: Python<'_>, dep: Bound<'_, PyAny>) -> PyResult<()> {
        self.dependencies
            .push(normalize_dependency(py, &dep)?.unbind());
        Ok(())
    }

    #[getter]
    fn dependencies(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let list = PyList::empty(py);
        for dep in &self.dependencies {
            list.append(dep.bind(py))?;
        }
        Ok(list.into_any().unbind())
    }
}

#[pyclass(name = "ComposedVisitor", module = "lightningcss")]
pub struct PyComposedVisitor {
    visitors: Vec<Py<PyAny>>,
}

fn normalize_dependency<'py>(
    py: Python<'py>,
    dep: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let dict = dep
        .cast::<PyDict>()
        .map_err(|_| PyTypeError::new_err("dependency must be a dict"))?;
    let dep_type: String = dict
        .get_item("type")?
        .ok_or_else(|| PyValueError::new_err("dependency is missing type"))?
        .extract()?;
    let out = PyDict::new(py);
    out.set_item("type", &dep_type)?;
    match dep_type.as_str() {
        "file" => {
            let path = dict
                .get_item("file_path")?
                .or(dict.get_item("filePath")?)
                .ok_or_else(|| PyValueError::new_err("file dependency requires file_path"))?;
            out.set_item("file_path", path)?;
        }
        "glob" => {
            let glob = dict
                .get_item("glob")?
                .or(dict.get_item("file_path")?)
                .or(dict.get_item("filePath")?)
                .ok_or_else(|| PyValueError::new_err("glob dependency requires glob"))?;
            out.set_item("glob", glob)?;
        }
        other => {
            return Err(PyValueError::new_err(format!(
                "unsupported dependency type: {other}"
            )));
        }
    }
    Ok(out.into_any())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisitStage {
    Enter,
    Exit,
}

struct Callback {
    obj: Py<PyAny>,
}

impl Callback {
    fn bind<'py>(&self, py: Python<'py>) -> Bound<'py, PyAny> {
        self.obj.bind(py).clone()
    }
}

struct NamedMap {
    obj: Py<PyAny>,
}

enum CallbackOrMap {
    Callback(Callback),
    Map(NamedMap),
}

struct Visitors {
    enter: Option<CallbackOrMap>,
    exit: Option<CallbackOrMap>,
}

impl Visitors {
    fn for_stage(&self, stage: VisitStage) -> Option<&CallbackOrMap> {
        match stage {
            VisitStage::Enter => self.enter.as_ref(),
            VisitStage::Exit => self.exit.as_ref(),
        }
    }

    fn empty() -> Self {
        Self {
            enter: None,
            exit: None,
        }
    }
}

pub struct PyVisitorEngine {
    stylesheet: Visitors,
    rule: Visitors,
    property: Visitors,
    length: Option<Callback>,
    angle: Option<Callback>,
    ratio: Option<Callback>,
    resolution: Option<Callback>,
    time: Option<Callback>,
    color: Option<Callback>,
    image: Visitors,
    url: Option<Callback>,
    media_query: Visitors,
    supports_condition: Visitors,
    custom_ident: Option<Callback>,
    dashed_ident: Option<Callback>,
    selector: Option<Callback>,
    token: Visitors,
    function: Visitors,
    variable: Visitors,
    env: Visitors,
    rule_fallback: Visitors,
    property_fallback: Visitors,
    function_fallback: Visitors,
    token_fallback: Visitors,
    env_fallback: Visitors,
    types: VisitTypes,
    composed: Vec<PyVisitorEngine>,
}

impl PyVisitorEngine {
    pub fn from_python(py: Python<'_>, visitor: &Bound<'_, PyAny>) -> PyResult<Self> {
        if visitor.is_instance_of::<PyComposedVisitor>() {
            let composed = visitor.cast::<PyComposedVisitor>()?;
            let mut engines = Vec::new();
            for item in &composed.borrow().visitors {
                engines.push(Self::from_python(py, item.bind(py))?);
            }
            return Ok(Self::compose(engines));
        }
        Self::from_single(visitor)
    }

    fn compose(engines: Vec<PyVisitorEngine>) -> Self {
        let mut types = VisitTypes::empty();
        for engine in &engines {
            types |= engine.types;
        }
        Self {
            stylesheet: Visitors::empty(),
            rule: Visitors::empty(),
            property: Visitors::empty(),
            length: None,
            angle: None,
            ratio: None,
            resolution: None,
            time: None,
            color: None,
            image: Visitors::empty(),
            url: None,
            media_query: Visitors::empty(),
            supports_condition: Visitors::empty(),
            custom_ident: None,
            dashed_ident: None,
            selector: None,
            token: Visitors::empty(),
            function: Visitors::empty(),
            variable: Visitors::empty(),
            env: Visitors::empty(),
            rule_fallback: Visitors::empty(),
            property_fallback: Visitors::empty(),
            function_fallback: Visitors::empty(),
            token_fallback: Visitors::empty(),
            env_fallback: Visitors::empty(),
            types,
            composed: engines,
        }
    }

    fn from_single(visitor: &Bound<'_, PyAny>) -> PyResult<Self> {
        let mut types = VisitTypes::empty();

        let stylesheet = Visitors {
            enter: lookup_callback(visitor, &["visit_stylesheet", "StyleSheet"])?,
            exit: lookup_callback(visitor, &["visit_stylesheet_exit", "StyleSheetExit"])?,
        };
        if stylesheet.enter.is_some() || stylesheet.exit.is_some() {
            types |= VisitTypes::RULES;
        }

        let rule = Visitors {
            enter: lookup_rule_like(visitor, &["visit_rule", "Rule"], &["rules"])?,
            exit: lookup_rule_like(visitor, &["visit_rule_exit", "RuleExit"], &["rules_exit"])?,
        };
        let rule_fallback = Visitors {
            enter: lookup_callback(visitor, &["visit_rule", "Rule"])?,
            exit: lookup_callback(visitor, &["visit_rule_exit", "RuleExit"])?,
        };
        if rule.enter.is_some() || rule.exit.is_some() {
            types |= VisitTypes::RULES;
        }

        let property = Visitors {
            enter: lookup_rule_like(
                visitor,
                &["visit_property", "Property", "Declaration"],
                &["properties"],
            )?,
            exit: lookup_rule_like(
                visitor,
                &["visit_property_exit", "PropertyExit", "DeclarationExit"],
                &["properties_exit"],
            )?,
        };
        if property.enter.is_some() || property.exit.is_some() {
            types |= VisitTypes::PROPERTIES;
        }
        let property_fallback = Visitors {
            enter: lookup_callback(visitor, &["visit_property", "Property", "Declaration"])?,
            exit: lookup_callback(
                visitor,
                &["visit_property_exit", "PropertyExit", "DeclarationExit"],
            )?,
        };

        let length = lookup_fn(visitor, &["visit_length", "Length"])?;
        if length.is_some() {
            types |= VisitTypes::LENGTHS;
        }
        let angle = lookup_fn(visitor, &["visit_angle", "Angle"])?;
        if angle.is_some() {
            types |= VisitTypes::ANGLES;
        }
        let ratio = lookup_fn(visitor, &["visit_ratio", "Ratio"])?;
        if ratio.is_some() {
            types |= VisitTypes::RATIOS;
        }
        let resolution = lookup_fn(visitor, &["visit_resolution", "Resolution"])?;
        if resolution.is_some() {
            types |= VisitTypes::RESOLUTIONS;
        }
        let time = lookup_fn(visitor, &["visit_time", "Time"])?;
        if time.is_some() {
            types |= VisitTypes::TIMES;
        }
        let color = lookup_fn(visitor, &["visit_color", "Color"])?;
        if color.is_some() {
            types |= VisitTypes::COLORS;
        }
        let image = Visitors {
            enter: lookup_callback(visitor, &["visit_image", "Image"])?,
            exit: lookup_callback(visitor, &["visit_image_exit", "ImageExit"])?,
        };
        if image.enter.is_some() || image.exit.is_some() {
            types |= VisitTypes::IMAGES;
        }
        let url = lookup_fn(visitor, &["visit_url", "Url"])?;
        if url.is_some() {
            types |= VisitTypes::URLS;
        }
        let media_query = Visitors {
            enter: lookup_callback(visitor, &["visit_media_query", "MediaQuery"])?,
            exit: lookup_callback(visitor, &["visit_media_query_exit", "MediaQueryExit"])?,
        };
        if media_query.enter.is_some() || media_query.exit.is_some() {
            types |= VisitTypes::MEDIA_QUERIES;
        }
        let supports_condition = Visitors {
            enter: lookup_callback(visitor, &["visit_supports_condition", "SupportsCondition"])?,
            exit: lookup_callback(
                visitor,
                &["visit_supports_condition_exit", "SupportsConditionExit"],
            )?,
        };
        if supports_condition.enter.is_some() || supports_condition.exit.is_some() {
            types |= VisitTypes::SUPPORTS_CONDITIONS;
        }
        let custom_ident = lookup_fn(visitor, &["visit_custom_ident", "CustomIdent"])?;
        if custom_ident.is_some() {
            types |= VisitTypes::CUSTOM_IDENTS;
        }
        let dashed_ident = lookup_fn(visitor, &["visit_dashed_ident", "DashedIdent"])?;
        if dashed_ident.is_some() {
            types |= VisitTypes::DASHED_IDENTS;
        }
        let selector = lookup_fn(visitor, &["visit_selector", "Selector"])?;
        if selector.is_some() {
            types |= VisitTypes::SELECTORS;
        }
        let token = Visitors {
            enter: lookup_rule_like(visitor, &["visit_token", "Token"], &["tokens"])?,
            exit: None,
        };
        if token.enter.is_some() {
            types |= VisitTypes::TOKENS;
        }
        let token_fallback = Visitors {
            enter: lookup_callback(visitor, &["visit_token", "Token"])?,
            exit: None,
        };
        let function = Visitors {
            enter: lookup_rule_like(visitor, &["visit_function", "Function"], &["functions"])?,
            exit: lookup_rule_like(
                visitor,
                &["visit_function_exit", "FunctionExit"],
                &["functions_exit"],
            )?,
        };
        if function.enter.is_some() || function.exit.is_some() {
            types |= VisitTypes::TOKENS | VisitTypes::FUNCTIONS;
        }
        let function_fallback = Visitors {
            enter: lookup_callback(visitor, &["visit_function", "Function"])?,
            exit: lookup_callback(visitor, &["visit_function_exit", "FunctionExit"])?,
        };
        let variable = Visitors {
            enter: lookup_callback(visitor, &["visit_variable", "Variable"])?,
            exit: lookup_callback(visitor, &["visit_variable_exit", "VariableExit"])?,
        };
        if variable.enter.is_some() || variable.exit.is_some() {
            types |= VisitTypes::TOKENS | VisitTypes::VARIABLES;
        }
        let env = Visitors {
            enter: lookup_rule_like(
                visitor,
                &["visit_environment_variable", "EnvironmentVariable"],
                &["environment_variables"],
            )?,
            exit: lookup_rule_like(
                visitor,
                &["visit_environment_variable_exit", "EnvironmentVariableExit"],
                &["environment_variables_exit"],
            )?,
        };
        if env.enter.is_some() || env.exit.is_some() {
            types |=
                VisitTypes::TOKENS | VisitTypes::MEDIA_QUERIES | VisitTypes::ENVIRONMENT_VARIABLES;
        }
        let env_fallback = Visitors {
            enter: lookup_callback(visitor, &["visit_environment_variable", "EnvironmentVariable"])?,
            exit: lookup_callback(
                visitor,
                &[
                    "visit_environment_variable_exit",
                    "EnvironmentVariableExit",
                ],
            )?,
        };

        Ok(Self {
            stylesheet,
            rule,
            property,
            length,
            angle,
            ratio,
            resolution,
            time,
            color,
            image,
            url,
            media_query,
            supports_condition,
            custom_ident,
            dashed_ident,
            selector,
            token,
            function,
            variable,
            env,
            rule_fallback,
            property_fallback,
            function_fallback,
            token_fallback,
            env_fallback,
            types,
            composed: Vec::new(),
        })
    }

    fn is_composed(&self) -> bool {
        !self.composed.is_empty()
    }
}

fn lookup_attr<'py>(obj: &Bound<'py, PyAny>, name: &str) -> PyResult<Option<Bound<'py, PyAny>>> {
    if let Ok(dict) = obj.cast::<PyDict>() {
        return Ok(dict.get_item(name)?);
    }
    match obj.getattr(name) {
        Ok(value) => {
            if value.is_none() {
                Ok(None)
            } else {
                Ok(Some(value))
            }
        }
        Err(err) if err.is_instance_of::<PyAttributeError>(obj.py()) => Ok(None),
        Err(err) => Err(err),
    }
}

fn lookup_any<'py>(obj: &Bound<'py, PyAny>, names: &[&str]) -> PyResult<Option<Bound<'py, PyAny>>> {
    for name in names {
        if let Some(value) = lookup_attr(obj, name)? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn lookup_fn(obj: &Bound<'_, PyAny>, names: &[&str]) -> PyResult<Option<Callback>> {
    if let Some(value) = lookup_any(obj, names)? {
        if value.is_callable() {
            return Ok(Some(Callback {
                obj: value.unbind(),
            }));
        }
    }
    Ok(None)
}

fn lookup_callback(obj: &Bound<'_, PyAny>, names: &[&str]) -> PyResult<Option<CallbackOrMap>> {
    Ok(lookup_fn(obj, names)?.map(CallbackOrMap::Callback))
}

fn lookup_rule_like(
    obj: &Bound<'_, PyAny>,
    call_names: &[&str],
    map_names: &[&str],
) -> PyResult<Option<CallbackOrMap>> {
    if let Some(map) = lookup_any(obj, map_names)? {
        if map.cast::<PyDict>().is_ok() {
            return Ok(Some(CallbackOrMap::Map(NamedMap { obj: map.unbind() })));
        }
        if map.is_callable() {
            return Ok(Some(CallbackOrMap::Callback(Callback {
                obj: map.unbind(),
            })));
        }
    }
    if let Some(value) = lookup_any(obj, call_names)? {
        if value.cast::<PyDict>().is_ok() {
            return Ok(Some(CallbackOrMap::Map(NamedMap { obj: value.unbind() })));
        }
        if value.is_callable() {
            return Ok(Some(CallbackOrMap::Callback(Callback {
                obj: value.unbind(),
            })));
        }
    }
    Ok(None)
}

fn named_from_map<'py>(
    py: Python<'py>,
    map: &NamedMap,
    name: &str,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let obj = map.obj.bind(py);
    if let Ok(dict) = obj.cast::<PyDict>() {
        if let Some(value) = dict.get_item(name)? {
            if value.is_callable() {
                return Ok(Some(value));
            }
        }
    }
    Ok(None)
}

fn custom_from_map<'py>(
    py: Python<'py>,
    map: &NamedMap,
    key: &str,
    name: &str,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let obj = map.obj.bind(py);
    let Ok(dict) = obj.cast::<PyDict>() else {
        return Ok(None);
    };
    let Some(value) = dict.get_item(key)? else {
        return Ok(None);
    };
    if value.is_callable() {
        return Ok(Some(value));
    }
    if let Ok(inner) = value.cast::<PyDict>() {
        if let Some(cb) = inner.get_item(name)? {
            if cb.is_callable() {
                return Ok(Some(cb));
            }
        }
    }
    Ok(None)
}

fn to_python<'py, T: Serialize>(py: Python<'py>, value: &T) -> PyResult<Bound<'py, PyAny>> {
    crate::ast_codec::encode(py, value)
}

fn python_to_json(obj: &Bound<'_, PyAny>) -> PyResult<serde_json::Value> {
    depythonize(obj)
        .map_err(|e| PyValueError::new_err(format!("Failed to read visitor return value: {e}")))
}

fn coerce_json_numbers(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Number(n) if n.is_i64() || n.is_u64() => n
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Number(n)),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(coerce_json_numbers).collect())
        }
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, coerce_json_numbers(v)))
                .collect(),
        ),
        other => other,
    }
}

fn adopt<'i, Owned, Borrowed>(value: Owned) -> Borrowed {
    assert_eq!(size_of::<Owned>(), size_of::<Borrowed>());
    let out = unsafe { std::ptr::read((&value as *const Owned).cast::<Borrowed>()) };
    forget(value);
    out
}

fn decode_json_error(first: impl std::fmt::Display, second: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(format!(
        "Failed to convert visitor return value: {second}; original error: {first}"
    ))
}

macro_rules! decode_ast_json {
    ($json:expr, $ty:ty) => {{
        <$ty as Deserialize>::deserialize(&$json)
            .map(IntoOwned::into_owned)
            .map_err(|e| e.to_string())
    }};
}

macro_rules! decode_ast {
    ($obj:expr, $ty:ty) => {{
        let obj = $obj;
        match crate::ast_codec::decode::<$ty>(obj) {
            Ok(parsed) => Ok(parsed.into_owned()),
            Err(first) => {
                let json = python_to_json(obj)?;
                match decode_ast_json!(json, $ty) {
                    Ok(parsed) => Ok(parsed),
                    Err(_) => {
                        let coerced = coerce_json_numbers(json);
                        decode_ast_json!(coerced, $ty).map_err(|e| decode_json_error(first, e))
                    }
                }
            }
        }
    }};
}

macro_rules! decode_ast_list {
    ($obj:expr, $ty:ty) => {{
        let obj = $obj;
        let mut out = Vec::new();
        for item in obj.try_iter()? {
            let item = item?;
            out.push(decode_ast!(&item, $ty)?);
        }
        Ok::<_, PyErr>(out)
    }};
}

macro_rules! decode_list_or_ast {
    ($obj:expr, $ty:ty, $is_vec:expr) => {{
        let obj = $obj;
        if is_list(obj) {
            if $is_vec {
                // Keep `?` inside a closure so a failed list decode can fall back
                // to a single value. Selectors are lists of components, so a
                // returned selector looks like a list of non-selectors.
                match (|| -> PyResult<Vec<_>> {
                    let mut out = Vec::new();
                    for item in obj.try_iter()? {
                        let item = item?;
                        out.push(decode_ast!(&item, $ty)?);
                    }
                    Ok(out)
                })() {
                    Ok(values) => Ok(ValueOrVec::Vec(values)),
                    Err(_) => decode_ast!(obj, $ty).map(ValueOrVec::Value),
                }
            } else {
                decode_ast_list!(obj, $ty).map(ValueOrVec::Vec)
            }
        } else {
            decode_ast!(obj, $ty).map(ValueOrVec::Value)
        }
    }};
}

fn decode_owned<T: DeserializeOwned>(obj: &Bound<'_, PyAny>) -> PyResult<T> {
    match crate::ast_codec::decode::<T>(obj) {
        Ok(value) => Ok(value),
        Err(_) => {
            let json = coerce_json_numbers(python_to_json(obj)?);
            serde_json::from_value(json).map_err(|e| {
                PyValueError::new_err(format!("Failed to convert visitor return value: {e}"))
            })
        }
    }
}

fn is_list(obj: &Bound<'_, PyAny>) -> bool {
    obj.is_instance_of::<PyList>() || obj.is_instance_of::<PyTuple>()
}

enum ValueOrVec<T> {
    Value(T),
    Vec(Vec<T>),
}

fn decode_tokens(obj: &Bound<'_, PyAny>) -> PyResult<ValueOrVec<TokenOrValue<'static>>> {
    if let Some(raw) = crate::ast_codec::raw_css(obj)? {
        let parsed = TokenList::parse_string_with_options(&raw, ParserOptions::default())
            .map_err(|_| PyValueError::new_err("Could not parse raw token value"))?;
        return Ok(ValueOrVec::Vec(parsed.into_owned().0));
    }
    decode_list_or_ast!(obj, TokenOrValue<'_>, false)
}

fn call_cb<'py>(
    py: Python<'py>,
    callback: &Callback,
    arg: &Bound<'py, PyAny>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let result = callback.bind(py).call1((arg,))?;
    if result.is_none() {
        Ok(None)
    } else {
        Ok(Some(result))
    }
}

fn wrap_rule<'py>(
    py: Python<'py>,
    rule_type: &str,
    value: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    crate::ast_codec::tagged(py, "type", rule_type, value)
}

fn wrap_custom_or_unknown_result<'py>(
    py: Python<'py>,
    rule_type: &str,
    result: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if is_list(&result) {
        let out = PyList::empty(py);
        for item in result.try_iter()? {
            let item = item?;
            if dict_has(&item, "type") {
                out.append(item)?;
            } else {
                out.append(wrap_rule(py, rule_type, item)?)?;
            }
        }
        return Ok(out.into_any());
    }
    if dict_has(&result, "type") {
        Ok(result)
    } else {
        wrap_rule(py, rule_type, result)
    }
}

fn wrap_custom_property<'py>(
    py: Python<'py>,
    value: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    crate::ast_codec::property(py, "custom", value)
}

fn wrap_custom_property_result<'py>(
    py: Python<'py>,
    result: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if is_list(&result) {
        let out = PyList::empty(py);
        for item in result.try_iter()? {
            let item = item?;
            if dict_has(&item, "property") {
                out.append(item)?;
            } else {
                out.append(wrap_custom_property(py, item)?)?;
            }
        }
        return Ok(out.into_any());
    }
    if dict_has(&result, "property") {
        Ok(result)
    } else {
        wrap_custom_property(py, result)
    }
}

fn node_get<'py>(obj: &Bound<'py, PyAny>, key: &str) -> Option<Bound<'py, PyAny>> {
    if let Ok(dict) = obj.cast::<PyDict>() {
        return dict.get_item(key).ok().flatten();
    }
    obj.getattr(key).ok()
}

fn dict_has(obj: &Bound<'_, PyAny>, key: &str) -> bool {
    node_get(obj, key).is_some()
}

fn dict_string(obj: &Bound<'_, PyAny>, key: &str) -> Option<String> {
    node_get(obj, key).and_then(|v| v.extract::<String>().ok())
}

trait List<V>: Index<usize, Output = V> + IndexMut<usize, Output = V> {
    fn list_len(&self) -> usize;
    fn list_remove(&mut self, i: usize);
    fn list_replace(&mut self, i: usize, items: Vec<V>);
}

impl<V> List<V> for Vec<V> {
    fn list_len(&self) -> usize {
        Vec::len(self)
    }
    fn list_remove(&mut self, i: usize) {
        Vec::remove(self, i);
    }
    fn list_replace(&mut self, i: usize, items: Vec<V>) {
        self.splice(i..i + 1, items);
    }
}

impl<V, A: smallvec::Array<Item = V>> List<V> for SmallVec<A> {
    fn list_len(&self) -> usize {
        SmallVec::len(self)
    }
    fn list_remove(&mut self, i: usize) {
        SmallVec::remove(self, i);
    }
    fn list_replace(&mut self, i: usize, items: Vec<V>) {
        let len = items.len();
        let mut iter = items.into_iter();
        self[i] = iter.next().unwrap();
        if len > 1 {
            self.insert_many(i + 1, iter);
        }
    }
}

impl<'i> List<CssRule<'i, AtRule<'i>>> for CssRuleList<'i, AtRule<'i>> {
    fn list_len(&self) -> usize {
        self.0.len()
    }
    fn list_remove(&mut self, i: usize) {
        self[i] = CssRule::Ignored;
    }
    fn list_replace(&mut self, i: usize, items: Vec<CssRule<'i, AtRule<'i>>>) {
        self.0.splice(i..i + 1, items);
    }
}

fn has_stage(entry: &Visitors, stage: VisitStage) -> bool {
    entry.for_stage(stage).is_some()
}

fn wants_rule(engine: &PyVisitorEngine, stage: VisitStage) -> bool {
    if engine.is_composed() {
        engine.composed.iter().any(|child| wants_rule(child, stage))
    } else {
        has_stage(&engine.rule, stage)
    }
}

fn wants_property(engine: &PyVisitorEngine, stage: VisitStage) -> bool {
    if engine.is_composed() {
        engine
            .composed
            .iter()
            .any(|child| wants_property(child, stage))
    } else {
        has_stage(&engine.property, stage)
    }
}

fn wants_stylesheet(engine: &PyVisitorEngine, stage: VisitStage) -> bool {
    if engine.is_composed() {
        engine
            .composed
            .iter()
            .any(|child| wants_stylesheet(child, stage))
    } else {
        has_stage(&engine.stylesheet, stage)
    }
}

fn wants_image(engine: &PyVisitorEngine, stage: VisitStage) -> bool {
    if engine.is_composed() {
        engine.composed.iter().any(|child| wants_image(child, stage))
    } else {
        has_stage(&engine.image, stage)
    }
}

fn wants_supports(engine: &PyVisitorEngine, stage: VisitStage) -> bool {
    if engine.is_composed() {
        engine
            .composed
            .iter()
            .any(|child| wants_supports(child, stage))
    } else {
        has_stage(&engine.supports_condition, stage)
    }
}

fn wants_media(engine: &PyVisitorEngine, stage: VisitStage) -> bool {
    if engine.is_composed() {
        engine.composed.iter().any(|child| wants_media(child, stage))
    } else {
        has_stage(&engine.media_query, stage)
    }
}

fn wants_tokens(engine: &PyVisitorEngine, stage: VisitStage) -> bool {
    if engine.is_composed() {
        engine
            .composed
            .iter()
            .any(|child| wants_tokens(child, stage))
    } else {
        has_stage(&engine.function, stage)
            || has_stage(&engine.function_fallback, stage)
            || has_stage(&engine.variable, stage)
            || has_stage(&engine.env, stage)
            || has_stage(&engine.env_fallback, stage)
            || has_stage(&engine.token, stage)
            || has_stage(&engine.token_fallback, stage)
    }
}

fn apply_rule<'py, 'i>(
    py: Python<'py>,
    engine: &PyVisitorEngine,
    rule: &CssRule<'i, AtRule<'i>>,
    stage: VisitStage,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    if !wants_rule(engine, stage) {
        return Ok(None);
    }
    let item = crate::ast_lazy::lazy_arg(py, rule)?.into_any();
    let result = if engine.is_composed() {
        apply_composed_list(py, &engine.composed, item.clone(), |engine, item| {
            apply_rule_single(py, engine, item, stage)
        })
    } else {
        apply_rule_single(py, engine, &item, stage)
    }?;
    crate::ast_lazy::finish_lazy(&item, result)
}

fn apply_rule_single<'py>(
    py: Python<'py>,
    engine: &PyVisitorEngine,
    rule_py: &Bound<'py, PyAny>,
    stage: VisitStage,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let Some(entry) = engine.rule.for_stage(stage) else {
        return Ok(None);
    };
    match entry {
        CallbackOrMap::Callback(cb) => call_cb(py, cb, rule_py),
        CallbackOrMap::Map(map) => {
            let rule_type = dict_string(rule_py, "type").unwrap_or_default();
            if rule_type == "unknown" || rule_type == "custom" {
                let value = node_get(rule_py, "value")
                    .ok_or_else(|| PyValueError::new_err("rule is missing value"))?;
                let name = dict_string(&value, "name").unwrap_or_default();
                if let Some(cb) = custom_from_map(py, map, &rule_type, &name)? {
                    return match call_cb(py, &Callback { obj: cb.unbind() }, &value)? {
                        Some(result) => Ok(Some(wrap_custom_or_unknown_result(
                            py, &rule_type, result,
                        )?)),
                        None => Ok(None),
                    };
                }
            }
            if let Some(cb) = named_from_map(py, map, &rule_type)? {
                call_cb(py, &Callback { obj: cb.unbind() }, rule_py)
            } else {
                call_stage_cb(py, engine.rule_fallback.for_stage(stage), rule_py)
            }
        }
    }
}

fn apply_property<'py, 'i>(
    py: Python<'py>,
    engine: &PyVisitorEngine,
    property: &Property<'i>,
    stage: VisitStage,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    if !wants_property(engine, stage) {
        return Ok(None);
    }
    let item = crate::ast_lazy::lazy_arg(py, property)?.into_any();
    let result = if engine.is_composed() {
        apply_composed_list(py, &engine.composed, item.clone(), |engine, item| {
            apply_property_single(py, engine, item, stage)
        })
    } else {
        apply_property_single(py, engine, &item, stage)
    }?;
    crate::ast_lazy::finish_lazy(&item, result)
}

fn apply_property_single<'py>(
    py: Python<'py>,
    engine: &PyVisitorEngine,
    property_py: &Bound<'py, PyAny>,
    stage: VisitStage,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let Some(entry) = engine.property.for_stage(stage) else {
        return Ok(None);
    };
    match entry {
        CallbackOrMap::Callback(cb) => call_cb(py, cb, property_py),
        CallbackOrMap::Map(map) => {
            let prop_name = dict_string(property_py, "property").unwrap_or_default();
            if prop_name == "custom" {
                let value = node_get(property_py, "value")
                    .ok_or_else(|| PyValueError::new_err("custom property is missing value"))?;
                let name = dict_string(&value, "name").unwrap_or_default();
                if let Some(cb) = custom_from_map(py, map, "custom", &name)? {
                    return match call_cb(py, &Callback { obj: cb.unbind() }, &value)? {
                        Some(result) => Ok(Some(wrap_custom_property_result(py, result)?)),
                        None => Ok(None),
                    };
                }
            }
            let lookup = if prop_name == "unparsed" {
                unparsed_property_name(property_py).unwrap_or(prop_name)
            } else {
                prop_name
            };
            if let Some(cb) = named_from_map(py, map, &lookup)? {
                call_cb(py, &Callback { obj: cb.unbind() }, property_py)
            } else {
                call_stage_cb(py, engine.property_fallback.for_stage(stage), property_py)
            }
        }
    }
}

fn unparsed_property_name(property_py: &Bound<'_, PyAny>) -> Option<String> {
    let value = node_get(property_py, "value")?;
    let id = node_get(&value, "propertyId")?;
    if let Ok(name) = id.extract::<String>() {
        return Some(name);
    }
    dict_string(&id, "property")
}

fn apply_composed_list<'py, F>(
    py: Python<'py>,
    engines: &[PyVisitorEngine],
    item: Bound<'py, PyAny>,
    mut apply: F,
) -> PyResult<Option<Bound<'py, PyAny>>>
where
    F: FnMut(&PyVisitorEngine, &Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyAny>>>,
{
    let mut arr: Vec<Bound<'py, PyAny>> = vec![item];
    let mut mutated = false;
    let mut seen = vec![false; engines.len()];
    let mut i = 0;
    while i < arr.len() {
        seen.fill(false);
        let mut v = 0;
        while v < engines.len() && i < arr.len() {
            if seen[v] {
                v += 1;
                continue;
            }
            match apply(&engines[v], &arr[i])? {
                Some(result) if is_list(&result) => {
                    let items: Vec<_> = result.try_iter()?.collect::<PyResult<Vec<_>>>()?;
                    if items.is_empty() {
                        arr.remove(i);
                    } else {
                        arr.splice(i..i + 1, items);
                    }
                    mutated = true;
                    seen[v] = true;
                    v = 0;
                }
                Some(result) => {
                    arr[i] = result;
                    mutated = true;
                    seen[v] = true;
                    v = 0;
                }
                None => v += 1,
            }
        }
        i += 1;
    }
    if !mutated {
        Ok(None)
    } else if arr.len() == 1 {
        Ok(Some(arr.remove(0)))
    } else {
        Ok(Some(PyList::new(py, arr)?.into_any()))
    }
}

fn apply_simple_composed<'py, T, F>(
    py: Python<'py>,
    engines: &[PyVisitorEngine],
    value: &T,
    mut apply: F,
) -> PyResult<Option<Bound<'py, PyAny>>>
where
    T: Serialize,
    F: FnMut(&PyVisitorEngine, &Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyAny>>>,
{
    let mut current = to_python(py, value)?;
    let mut mutated = false;
    for engine in engines {
        if let Some(result) = apply(engine, &current)? {
            current = result;
            mutated = true;
        }
    }
    Ok(if mutated { Some(current) } else { None })
}

fn token_inner<'py, 'i>(py: Python<'py>, value: &TokenOrValue<'i>) -> PyResult<Bound<'py, PyAny>> {
    match value {
        TokenOrValue::Function(f) => to_python(py, f),
        TokenOrValue::Var(v) => to_python(py, v),
        TokenOrValue::Env(v) => to_python(py, v),
        TokenOrValue::Token(t) => to_python(py, t),
        other => to_python(py, other),
    }
}

fn apply_token<'py, 'i>(
    py: Python<'py>,
    engine: &PyVisitorEngine,
    value: &TokenOrValue<'i>,
    stage: VisitStage,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    if !wants_tokens(engine, stage) {
        return Ok(None);
    }
    if engine.is_composed() {
        let wrapped = to_python(py, value)?;
        apply_composed_list(py, &engine.composed, wrapped, |engine, item| {
            apply_token_wrapped(py, engine, item, stage)
        })
    } else {
        apply_token_direct(py, engine, value, stage)
    }
}

fn apply_token_direct<'py, 'i>(
    py: Python<'py>,
    engine: &PyVisitorEngine,
    value: &TokenOrValue<'i>,
    stage: VisitStage,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    match value {
        TokenOrValue::Function(f) => {
            if engine.function.for_stage(stage).is_none()
                && engine.function_fallback.for_stage(stage).is_none()
            {
                return Ok(None);
            }
            let payload = to_python(py, f)?;
            call_named_or_generic(
                py,
                engine.function.for_stage(stage),
                engine.function_fallback.for_stage(stage),
                &payload,
                Some(f.name.0.as_ref().to_string()),
            )
        }
        TokenOrValue::Var(v) => {
            if engine.variable.for_stage(stage).is_none() {
                return Ok(None);
            }
            let payload = to_python(py, v)?;
            match engine.variable.for_stage(stage) {
                Some(CallbackOrMap::Callback(cb)) => call_cb(py, cb, &payload),
                _ => Ok(None),
            }
        }
        TokenOrValue::Env(e) => {
            if engine.env.for_stage(stage).is_none()
                && engine.env_fallback.for_stage(stage).is_none()
            {
                return Ok(None);
            }
            let payload = to_python(py, e)?;
            call_named_or_generic(
                py,
                engine.env.for_stage(stage),
                engine.env_fallback.for_stage(stage),
                &payload,
                Some(e.name.name().to_string()),
            )
        }
        TokenOrValue::Token(t) => {
            if engine.token.for_stage(stage).is_none()
                && engine.token_fallback.for_stage(stage).is_none()
            {
                return Ok(None);
            }
            let payload = to_python(py, t)?;
            call_named_or_generic(
                py,
                engine.token.for_stage(stage),
                engine.token_fallback.for_stage(stage),
                &payload,
                token_type_name(t),
            )
        }
        _ => Ok(None),
    }
}

fn apply_token_wrapped<'py>(
    py: Python<'py>,
    engine: &PyVisitorEngine,
    item: &Bound<'py, PyAny>,
    stage: VisitStage,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let token_type = dict_string(item, "type").unwrap_or_default();
    let value = node_get(item, "value").unwrap_or_else(|| item.clone());
    let result = match token_type.as_str() {
        "function" => call_named_or_generic(
            py,
            engine.function.for_stage(stage),
            engine.function_fallback.for_stage(stage),
            &value,
            dict_string(&value, "name"),
        )?,
        "var" => match engine.variable.for_stage(stage) {
            Some(CallbackOrMap::Callback(cb)) => call_cb(py, cb, &value)?,
            _ => None,
        },
        "env" => call_named_or_generic(
            py,
            engine.env.for_stage(stage),
            engine.env_fallback.for_stage(stage),
            &value,
            env_name_from_py(&value),
        )?,
        "token" => call_named_or_generic(
            py,
            engine.token.for_stage(stage),
            engine.token_fallback.for_stage(stage),
            &value,
            dict_string(&value, "type"),
        )?,
        "length" => call_leaf(py, engine.length.as_ref(), &value)?,
        "angle" => call_leaf(py, engine.angle.as_ref(), &value)?,
        "time" => call_leaf(py, engine.time.as_ref(), &value)?,
        "resolution" => call_leaf(py, engine.resolution.as_ref(), &value)?,
        "color" => call_leaf(py, engine.color.as_ref(), &value)?,
        "url" => call_leaf(py, engine.url.as_ref(), &value)?,
        "dashed-ident" => call_leaf(py, engine.dashed_ident.as_ref(), &value)?,
        _ => None,
    };
    match result {
        Some(result) => Ok(Some(rewrap_token_result(py, &token_type, result)?)),
        None => Ok(None),
    }
}

fn rewrap_token_result<'py>(
    py: Python<'py>,
    token_type: &str,
    result: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if matches!(
        token_type,
        "length" | "angle" | "time" | "resolution" | "color" | "url" | "dashed-ident"
    ) {
        if is_list(&result) {
            let out = PyList::empty(py);
            for item in result.try_iter()? {
                out.append(wrap_typed(py, token_type, item?)?)?;
            }
            return Ok(out.into_any());
        }
        if dict_has(&result, "type") || dict_has(&result, "raw") {
            return Ok(result);
        }
        return wrap_typed(py, token_type, result);
    }
    Ok(result)
}

fn wrap_typed<'py>(
    py: Python<'py>,
    token_type: &str,
    value: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    crate::ast_codec::tagged(py, "type", token_type, value)
}

fn call_leaf<'py>(
    py: Python<'py>,
    callback: Option<&Callback>,
    item: &Bound<'py, PyAny>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    match callback {
        Some(cb) => call_cb(py, cb, item),
        None => Ok(None),
    }
}

fn token_type_name(token: &Token<'_>) -> Option<String> {
    Some(
        match token {
            Token::Ident(_) => "ident",
            Token::AtKeyword(_) => "at-keyword",
            Token::Hash(_) => "hash",
            Token::IDHash(_) => "id-hash",
            Token::String(_) => "string",
            Token::Number { .. } => "number",
            Token::Percentage { .. } => "percentage",
            Token::Dimension { .. } => "dimension",
            _ => return None,
        }
        .to_string(),
    )
}

fn env_name_from_py(value: &Bound<'_, PyAny>) -> Option<String> {
    let name = node_get(value, "name")?;
    if let Ok(s) = name.extract::<String>() {
        return Some(s);
    }
    dict_string(&name, "value").or_else(|| dict_string(&name, "ident"))
}

fn call_named_or_generic<'py>(
    py: Python<'py>,
    entry: Option<&CallbackOrMap>,
    fallback: Option<&CallbackOrMap>,
    payload: &Bound<'py, PyAny>,
    name: Option<String>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    match entry {
        Some(CallbackOrMap::Callback(cb)) => call_cb(py, cb, payload),
        Some(CallbackOrMap::Map(map)) => {
            if let Some(name) = name {
                if let Some(cb) = named_from_map(py, map, &name)? {
                    return call_cb(py, &Callback { obj: cb.unbind() }, payload);
                }
            }
            call_stage_cb(py, fallback, payload)
        }
        None => call_stage_cb(py, fallback, payload),
    }
}

fn decode_rule<'i>(obj: &Bound<'_, PyAny>) -> PyResult<ValueOrVec<CssRule<'i, AtRule<'i>>>> {
    let decoded = decode_list_or_ast!(obj, CssRule<'_, AtRule<'_>>, false)?;
    Ok(match decoded {
        ValueOrVec::Value(v) => ValueOrVec::Value(adopt(v)),
        ValueOrVec::Vec(v) => ValueOrVec::Vec(v.into_iter().map(adopt).collect()),
    })
}

fn decode_property<'i>(obj: &Bound<'_, PyAny>) -> PyResult<ValueOrVec<Property<'i>>> {
    if let Some(raw) = crate::ast_codec::raw_css(obj)? {
        if node_get(obj, "property").is_none() {
            let parsed = lightningcss::declaration::DeclarationBlock::parse_string(
                &raw,
                ParserOptions::default(),
            )
            .map_err(|_| PyValueError::new_err("Could not parse raw declaration value"))?
            .into_owned();
            let mut props = parsed.declarations;
            props.extend(parsed.important_declarations);
            return Ok(ValueOrVec::Vec(props.into_iter().map(adopt).collect()));
        }
    }
    let decoded = decode_list_or_ast!(obj, Property<'_>, false)?;
    Ok(match decoded {
        ValueOrVec::Value(v) => ValueOrVec::Value(adopt(v)),
        ValueOrVec::Vec(v) => ValueOrVec::Vec(v.into_iter().map(adopt).collect()),
    })
}

fn visit_rule_list_impl<'i>(
    engine: &mut PyVisitorEngine,
    rules: &mut CssRuleList<'i, AtRule<'i>>,
) -> PyResult<()> {
    let mut i = 0;
    while i < rules.list_len() {
        if matches!(rules[i], CssRule::Ignored) {
            i += 1;
            continue;
        }
        let replacement = Python::attach(|py| {
            match apply_rule(py, engine, &rules[i], VisitStage::Enter)? {
                Some(obj) => decode_rule(&obj).map(Some),
                None => Ok(None),
            }
        })?;
        match replacement {
            Some(ValueOrVec::Value(v)) => {
                rules[i] = v;
                rules[i].visit_children(engine)?;
                apply_rule_exit(engine, rules, i)?;
                i += 1;
            }
            Some(ValueOrVec::Vec(mut items)) => {
                if items.is_empty() {
                    rules.list_remove(i);
                } else {
                    let len = items.len();
                    for item in &mut items {
                        item.visit_children(engine)?;
                    }
                    rules.list_replace(i, items);
                    for offset in 0..len {
                        apply_rule_exit(engine, rules, i + offset)?;
                    }
                    i += len;
                }
            }
            None => {
                rules[i].visit_children(engine)?;
                apply_rule_exit(engine, rules, i)?;
                i += 1;
            }
        }
    }
    Ok(())
}

fn apply_rule_exit<'i>(
    engine: &mut PyVisitorEngine,
    rules: &mut CssRuleList<'i, AtRule<'i>>,
    i: usize,
) -> PyResult<()> {
    if i >= rules.list_len() || !wants_rule(engine, VisitStage::Exit) {
        return Ok(());
    }
    let replacement = Python::attach(|py| match apply_rule(py, engine, &rules[i], VisitStage::Exit)? {
        Some(obj) => decode_rule(&obj).map(Some),
        None => Ok(None),
    })?;
    match replacement {
        Some(ValueOrVec::Value(v)) => rules[i] = v,
        Some(ValueOrVec::Vec(items)) => {
            if items.is_empty() {
                rules.list_remove(i);
            } else {
                rules.list_replace(i, items);
            }
        }
        None => {}
    }
    Ok(())
}

fn visit_property_list<'i>(
    engine: &mut PyVisitorEngine,
    list: &mut Vec<Property<'i>>,
) -> PyResult<()> {
    let mut i = 0;
    while i < list.len() {
        let replacement = Python::attach(|py| {
            match apply_property(py, engine, &list[i], VisitStage::Enter)? {
                Some(obj) => decode_property(&obj).map(Some),
                None => Ok(None),
            }
        })?;
        match replacement {
            Some(ValueOrVec::Value(v)) => {
                list[i] = v;
                list[i].visit_children(engine)?;
                apply_property_exit(engine, list, i)?;
                i += 1;
            }
            Some(ValueOrVec::Vec(mut items)) => {
                if items.is_empty() {
                    list.remove(i);
                } else {
                    let len = items.len();
                    for item in &mut items {
                        item.visit_children(engine)?;
                    }
                    list.splice(i..i + 1, items);
                    for offset in 0..len {
                        apply_property_exit(engine, list, i + offset)?;
                    }
                    i += len;
                }
            }
            None => {
                list[i].visit_children(engine)?;
                apply_property_exit(engine, list, i)?;
                i += 1;
            }
        }
    }
    Ok(())
}

fn apply_property_exit<'i>(
    engine: &mut PyVisitorEngine,
    list: &mut Vec<Property<'i>>,
    i: usize,
) -> PyResult<()> {
    if i >= list.len() || !wants_property(engine, VisitStage::Exit) {
        return Ok(());
    }
    let replacement = Python::attach(|py| {
        match apply_property(py, engine, &list[i], VisitStage::Exit)? {
            Some(obj) => decode_property(&obj).map(Some),
            None => Ok(None),
        }
    })?;
    match replacement {
        Some(ValueOrVec::Value(v)) => list[i] = v,
        Some(ValueOrVec::Vec(items)) => {
            if items.is_empty() {
                list.remove(i);
            } else {
                list.splice(i..i + 1, items);
            }
        }
        None => {}
    }
    Ok(())
}

fn visit_token_list_impl<'i>(
    engine: &mut PyVisitorEngine,
    tokens: &mut TokenList<'i>,
) -> PyResult<()> {
    let mut i = 0;
    while i < tokens.0.len() {
        let replacement: Option<ValueOrVec<TokenOrValue<'i>>> = Python::attach(
            |py| -> PyResult<Option<ValueOrVec<TokenOrValue<'i>>>> {
                match apply_token(py, engine, &tokens.0[i], VisitStage::Enter)? {
                    Some(obj) => {
                        let decoded = decode_tokens(&obj)?;
                        Ok(Some(adopt_tokens(decoded)))
                    }
                    None => Ok(None),
                }
            },
        )?;
        match replacement {
            Some(ValueOrVec::Value(v)) => {
                tokens.0[i] = v;
                tokens.0[i].visit_children(engine)?;
                apply_token_exit(engine, tokens, i)?;
                i += 1;
            }
            Some(ValueOrVec::Vec(mut items)) => {
                if items.is_empty() {
                    tokens.0.remove(i);
                } else {
                    let len = items.len();
                    for item in &mut items {
                        item.visit_children(engine)?;
                    }
                    tokens.0.splice(i..i + 1, items);
                    for offset in 0..len {
                        apply_token_exit(engine, tokens, i + offset)?;
                    }
                    i += len;
                }
            }
            None => {
                tokens.0[i].visit_children(engine)?;
                apply_token_exit(engine, tokens, i)?;
                i += 1;
            }
        }
    }
    Ok(())
}

fn adopt_tokens<'i>(value: ValueOrVec<TokenOrValue<'static>>) -> ValueOrVec<TokenOrValue<'i>> {
    match value {
        ValueOrVec::Value(v) => ValueOrVec::Value(adopt(v)),
        ValueOrVec::Vec(v) => ValueOrVec::Vec(v.into_iter().map(adopt).collect()),
    }
}

fn apply_token_exit<'i>(
    engine: &mut PyVisitorEngine,
    tokens: &mut TokenList<'i>,
    i: usize,
) -> PyResult<()> {
    if i >= tokens.0.len() || !wants_tokens(engine, VisitStage::Exit) {
        return Ok(());
    }
    let replacement: Option<ValueOrVec<TokenOrValue<'i>>> = Python::attach(
        |py| -> PyResult<Option<ValueOrVec<TokenOrValue<'i>>>> {
            match apply_token(py, engine, &tokens.0[i], VisitStage::Exit)? {
                Some(obj) => Ok(Some(adopt_tokens(decode_tokens(&obj)?))),
                None => Ok(None),
            }
        },
    )?;
    match replacement {
        Some(ValueOrVec::Value(v)) => tokens.0[i] = v,
        Some(ValueOrVec::Vec(items)) => {
            if items.is_empty() {
                tokens.0.remove(i);
            } else {
                tokens.0.splice(i..i + 1, items);
            }
        }
        None => {}
    }
    Ok(())
}

impl<'i> Visitor<'i, AtRule<'i>> for PyVisitorEngine {
    type Error = PyErr;

    fn visit_types(&self) -> VisitTypes {
        self.types
    }

    fn visit_stylesheet<'o>(
        &mut self,
        stylesheet: &mut StyleSheet<'i, 'o, AtRule<'i>>,
    ) -> Result<(), Self::Error> {
        if self.types.contains(VisitTypes::RULES) {
            maybe_replace_stylesheet(self, stylesheet, VisitStage::Enter)?;
            stylesheet.visit_children(self)?;
            maybe_replace_stylesheet(self, stylesheet, VisitStage::Exit)?;
            Ok(())
        } else {
            stylesheet.visit_children(self)
        }
    }

    fn visit_rule_list(
        &mut self,
        rules: &mut CssRuleList<'i, AtRule<'i>>,
    ) -> Result<(), Self::Error> {
        if self.types.contains(VisitTypes::RULES) {
            visit_rule_list_impl(self, rules)
        } else {
            rules.visit_children(self)
        }
    }

    fn visit_declaration_block(
        &mut self,
        decls: &mut DeclarationBlock<'i>,
    ) -> Result<(), Self::Error> {
        if self.types.contains(VisitTypes::PROPERTIES) {
            visit_property_list(self, &mut decls.important_declarations)?;
            visit_property_list(self, &mut decls.declarations)?;
            Ok(())
        } else {
            decls.visit_children(self)
        }
    }

    fn visit_length(&mut self, length: &mut LengthValue) -> Result<(), Self::Error> {
        visit_scalar_leaf(
            self,
            length,
            |e| e.length.as_ref(),
            encode_length,
            decode_length,
        )
    }

    fn visit_angle(&mut self, angle: &mut Angle) -> Result<(), Self::Error> {
        visit_scalar_leaf(self, angle, |e| e.angle.as_ref(), encode_angle, decode_angle)
    }

    fn visit_ratio(&mut self, ratio: &mut Ratio) -> Result<(), Self::Error> {
        visit_owned_leaf(self, ratio, |e| e.ratio.as_ref())
    }

    fn visit_resolution(&mut self, resolution: &mut Resolution) -> Result<(), Self::Error> {
        visit_scalar_leaf(
            self,
            resolution,
            |e| e.resolution.as_ref(),
            encode_resolution,
            decode_resolution,
        )
    }

    fn visit_time(&mut self, time: &mut Time) -> Result<(), Self::Error> {
        visit_scalar_leaf(self, time, |e| e.time.as_ref(), encode_time, decode_time)
    }

    fn visit_color(&mut self, color: &mut CssColor) -> Result<(), Self::Error> {
        visit_owned_leaf(self, color, |e| e.color.as_ref())
    }

    fn visit_image(&mut self, image: &mut Image<'i>) -> Result<(), Self::Error> {
        maybe_replace_image(self, image, VisitStage::Enter)?;
        image.visit_children(self)?;
        maybe_replace_image(self, image, VisitStage::Exit)
    }

    fn visit_url(&mut self, url: &mut Url<'i>) -> Result<(), Self::Error> {
        Python::attach(|py| {
            let result = if self.is_composed() {
                apply_simple_composed(py, &self.composed, url, |engine, item| {
                    call_leaf(py, engine.url.as_ref(), item)
                })?
            } else if let Some(cb) = self.url.as_ref() {
                let item = crate::ast_lazy::lazy_arg(py, url)?.into_any();
                let result = call_cb(py, cb, &item)?;
                crate::ast_lazy::finish_lazy(&item, result)?
            } else {
                None
            };
            if let Some(result) = result {
                if node_get(&result, "loc").is_none() {
                    if let Ok(dict) = result.cast::<PyDict>() {
                        dict.set_item("loc", to_python(py, &url.loc)?)?;
                    } else {
                        result.setattr("loc", to_python(py, &url.loc)?)?;
                    }
                }
                *url = adopt(decode_ast!(&result, Url<'_>)?);
            }
            Ok(())
        })
    }

    fn visit_media_list(&mut self, media: &mut MediaList<'i>) -> Result<(), Self::Error> {
        if !self.types.contains(VisitTypes::MEDIA_QUERIES) {
            return media.visit_children(self);
        }
        let mut i = 0;
        while i < media.media_queries.len() {
            let replacement: Option<ValueOrVec<MediaQuery<'i>>> = Python::attach(
                |py| -> PyResult<Option<ValueOrVec<MediaQuery<'i>>>> {
                    if !wants_media(self, VisitStage::Enter) {
                        return Ok(None);
                    }
                    let item = to_python(py, &media.media_queries[i])?;
                    let result = if self.is_composed() {
                        apply_composed_list(py, &self.composed, item, |engine, item| {
                            call_stage_cb(py, engine.media_query.for_stage(VisitStage::Enter), item)
                        })?
                    } else {
                        call_stage_cb(
                            py,
                            self.media_query.for_stage(VisitStage::Enter),
                            &item,
                        )?
                    };
                    match result {
                        Some(obj) => {
                            let decoded = decode_list_or_ast!(&obj, MediaQuery<'_>, false)?;
                            Ok(Some(match decoded {
                                ValueOrVec::Value(v) => ValueOrVec::Value(adopt(v)),
                                ValueOrVec::Vec(v) => {
                                    ValueOrVec::Vec(v.into_iter().map(adopt).collect())
                                }
                            }))
                        }
                        None => Ok(None),
                    }
                },
            )?;
            match replacement {
                Some(ValueOrVec::Value(v)) => {
                    media.media_queries[i] = v;
                    media.media_queries[i].visit_children(self)?;
                    media_exit(self, media, i)?;
                    i += 1;
                }
                Some(ValueOrVec::Vec(mut items)) => {
                    if items.is_empty() {
                        media.media_queries.remove(i);
                    } else {
                        let len = items.len();
                        for item in &mut items {
                            item.visit_children(self)?;
                        }
                        media.media_queries.splice(i..i + 1, items);
                        for offset in 0..len {
                            media_exit(self, media, i + offset)?;
                        }
                        i += len;
                    }
                }
                None => {
                    media.media_queries[i].visit_children(self)?;
                    media_exit(self, media, i)?;
                    i += 1;
                }
            }
        }
        Ok(())
    }

    fn visit_media_feature_value(
        &mut self,
        value: &mut MediaFeatureValue<'i>,
    ) -> Result<(), Self::Error> {
        if self.types.contains(VisitTypes::ENVIRONMENT_VARIABLES)
            && matches!(value, MediaFeatureValue::Env(_))
        {
            replace_media_env(self, value, VisitStage::Enter)?;
            value.visit_children(self)?;
            replace_media_env(self, value, VisitStage::Exit)?;
            return Ok(());
        }
        value.visit_children(self)
    }

    fn visit_supports_condition(
        &mut self,
        condition: &mut SupportsCondition<'i>,
    ) -> Result<(), Self::Error> {
        maybe_replace_supports(self, condition, VisitStage::Enter)?;
        condition.visit_children(self)?;
        maybe_replace_supports(self, condition, VisitStage::Exit)
    }

    fn visit_custom_ident(&mut self, ident: &mut CustomIdent<'_>) -> Result<(), Self::Error> {
        Python::attach(|py| {
            let result = if self.is_composed() {
                apply_simple_composed(py, &self.composed, ident, |engine, item| {
                    call_leaf(py, engine.custom_ident.as_ref(), item)
                })?
            } else if let Some(cb) = self.custom_ident.as_ref() {
                call_cb(py, cb, &to_python(py, ident)?)?
            } else {
                None
            };
            if let Some(result) = result {
                *ident = adopt(decode_ast!(&result, CustomIdent<'_>)?);
            }
            Ok(())
        })
    }

    fn visit_dashed_ident(&mut self, ident: &mut DashedIdent<'_>) -> Result<(), Self::Error> {
        Python::attach(|py| {
            let result = if self.is_composed() {
                apply_simple_composed(py, &self.composed, ident, |engine, item| {
                    call_leaf(py, engine.dashed_ident.as_ref(), item)
                })?
            } else if let Some(cb) = self.dashed_ident.as_ref() {
                call_cb(py, cb, &to_python(py, ident)?)?
            } else {
                None
            };
            if let Some(result) = result {
                *ident = adopt(decode_ast!(&result, DashedIdent<'_>)?);
            }
            Ok(())
        })
    }

    fn visit_selector_list(&mut self, selectors: &mut SelectorList<'i>) -> Result<(), Self::Error> {
        if self.selector.is_none() && !self.composed.iter().any(|e| e.selector.is_some()) {
            return Ok(());
        }
        let mut i = 0;
        while i < selectors.0.len() {
            let replacement: Option<ValueOrVec<Selector<'i>>> = Python::attach(
                |py| -> PyResult<Option<ValueOrVec<Selector<'i>>>> {
                let item = to_python(py, &selectors.0[i])?;
                let result = if self.is_composed() {
                    apply_composed_list(py, &self.composed, item, |engine, item| {
                        call_leaf(py, engine.selector.as_ref(), item)
                    })?
                } else if let Some(cb) = self.selector.as_ref() {
                    call_cb(py, cb, &item)?
                } else {
                    None
                };
                match result {
                    Some(obj) => {
                        let decoded = decode_list_or_ast!(&obj, Selector<'_>, true)?;
                        Ok(Some(match decoded {
                            ValueOrVec::Value(v) => ValueOrVec::Value(adopt(v)),
                            ValueOrVec::Vec(v) => {
                                ValueOrVec::Vec(v.into_iter().map(adopt).collect())
                            }
                        }))
                    }
                    None => Ok(None),
                }
                },
            )?;
            match replacement {
                Some(ValueOrVec::Value(v)) => {
                    selectors.0[i] = v;
                    i += 1;
                }
                Some(ValueOrVec::Vec(items)) => {
                    if items.is_empty() {
                        selectors.0.remove(i);
                    } else {
                        let len = items.len();
                        selectors.0.list_replace(i, items);
                        i += len;
                    }
                }
                None => i += 1,
            }
        }
        Ok(())
    }

    fn visit_token_list(&mut self, tokens: &mut TokenList<'i>) -> Result<(), Self::Error> {
        if self.types.contains(VisitTypes::TOKENS) {
            visit_token_list_impl(self, tokens)
        } else {
            tokens.visit_children(self)
        }
    }
}

fn call_stage_cb<'py>(
    py: Python<'py>,
    entry: Option<&CallbackOrMap>,
    item: &Bound<'py, PyAny>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    match entry {
        Some(CallbackOrMap::Callback(cb)) => call_cb(py, cb, item),
        _ => Ok(None),
    }
}

fn visit_scalar_leaf<T, G, E, D>(
    engine: &PyVisitorEngine,
    value: &mut T,
    get: G,
    encode: E,
    decode: D,
) -> PyResult<()>
where
    G: Fn(&PyVisitorEngine) -> Option<&Callback>,
    E: for<'a> Fn(Python<'a>, &T) -> PyResult<Bound<'a, PyAny>>,
    D: Fn(&Bound<'_, PyAny>) -> PyResult<T>,
{
    Python::attach(|py| {
        let result = if engine.is_composed() {
            let mut current = encode(py, value)?.unbind();
            let mut mutated = false;
            for child in &engine.composed {
                if let Some(result) = call_leaf(py, get(child), current.bind(py))? {
                    current = result.unbind();
                    mutated = true;
                }
            }
            if mutated {
                Some(current.into_bound(py))
            } else {
                None
            }
        } else if let Some(cb) = get(engine) {
            let encoded = encode(py, value)?;
            call_cb(py, cb, &encoded)?
        } else {
            None
        };
        if let Some(result) = result {
            *value = decode(&result)?;
        }
        Ok(())
    })
}

fn encode_length<'py>(py: Python<'py>, length: &LengthValue) -> PyResult<Bound<'py, PyAny>> {
    let (value, unit) = match length {
        LengthValue::Px(v) => (*v, "px"),
        LengthValue::In(v) => (*v, "in"),
        LengthValue::Cm(v) => (*v, "cm"),
        LengthValue::Mm(v) => (*v, "mm"),
        LengthValue::Q(v) => (*v, "q"),
        LengthValue::Pt(v) => (*v, "pt"),
        LengthValue::Pc(v) => (*v, "pc"),
        LengthValue::Em(v) => (*v, "em"),
        LengthValue::Rem(v) => (*v, "rem"),
        LengthValue::Ex(v) => (*v, "ex"),
        LengthValue::Rex(v) => (*v, "rex"),
        LengthValue::Ch(v) => (*v, "ch"),
        LengthValue::Rch(v) => (*v, "rch"),
        LengthValue::Cap(v) => (*v, "cap"),
        LengthValue::Rcap(v) => (*v, "rcap"),
        LengthValue::Ic(v) => (*v, "ic"),
        LengthValue::Ric(v) => (*v, "ric"),
        LengthValue::Lh(v) => (*v, "lh"),
        LengthValue::Rlh(v) => (*v, "rlh"),
        LengthValue::Vw(v) => (*v, "vw"),
        LengthValue::Lvw(v) => (*v, "lvw"),
        LengthValue::Svw(v) => (*v, "svw"),
        LengthValue::Dvw(v) => (*v, "dvw"),
        LengthValue::Cqw(v) => (*v, "cqw"),
        LengthValue::Vh(v) => (*v, "vh"),
        LengthValue::Lvh(v) => (*v, "lvh"),
        LengthValue::Svh(v) => (*v, "svh"),
        LengthValue::Dvh(v) => (*v, "dvh"),
        LengthValue::Cqh(v) => (*v, "cqh"),
        LengthValue::Vi(v) => (*v, "vi"),
        LengthValue::Svi(v) => (*v, "svi"),
        LengthValue::Lvi(v) => (*v, "lvi"),
        LengthValue::Dvi(v) => (*v, "dvi"),
        LengthValue::Cqi(v) => (*v, "cqi"),
        LengthValue::Vb(v) => (*v, "vb"),
        LengthValue::Svb(v) => (*v, "svb"),
        LengthValue::Lvb(v) => (*v, "lvb"),
        LengthValue::Dvb(v) => (*v, "dvb"),
        LengthValue::Cqb(v) => (*v, "cqb"),
        LengthValue::Vmin(v) => (*v, "vmin"),
        LengthValue::Svmin(v) => (*v, "svmin"),
        LengthValue::Lvmin(v) => (*v, "lvmin"),
        LengthValue::Dvmin(v) => (*v, "dvmin"),
        LengthValue::Cqmin(v) => (*v, "cqmin"),
        LengthValue::Vmax(v) => (*v, "vmax"),
        LengthValue::Svmax(v) => (*v, "svmax"),
        LengthValue::Lvmax(v) => (*v, "lvmax"),
        LengthValue::Dvmax(v) => (*v, "dvmax"),
        LengthValue::Cqmax(v) => (*v, "cqmax"),
    };
    crate::ast_codec::encode_scalar(py, value, unit)
}

fn decode_length(obj: &Bound<'_, PyAny>) -> PyResult<LengthValue> {
    if let Some((value, unit)) = crate::ast_codec::scalar_parts(obj)? {
        return Ok(match unit.as_str() {
            "px" => LengthValue::Px(value),
            "in" => LengthValue::In(value),
            "cm" => LengthValue::Cm(value),
            "mm" => LengthValue::Mm(value),
            "q" => LengthValue::Q(value),
            "pt" => LengthValue::Pt(value),
            "pc" => LengthValue::Pc(value),
            "em" => LengthValue::Em(value),
            "rem" => LengthValue::Rem(value),
            "ex" => LengthValue::Ex(value),
            "rex" => LengthValue::Rex(value),
            "ch" => LengthValue::Ch(value),
            "rch" => LengthValue::Rch(value),
            "cap" => LengthValue::Cap(value),
            "rcap" => LengthValue::Rcap(value),
            "ic" => LengthValue::Ic(value),
            "ric" => LengthValue::Ric(value),
            "lh" => LengthValue::Lh(value),
            "rlh" => LengthValue::Rlh(value),
            "vw" => LengthValue::Vw(value),
            "lvw" => LengthValue::Lvw(value),
            "svw" => LengthValue::Svw(value),
            "dvw" => LengthValue::Dvw(value),
            "cqw" => LengthValue::Cqw(value),
            "vh" => LengthValue::Vh(value),
            "lvh" => LengthValue::Lvh(value),
            "svh" => LengthValue::Svh(value),
            "dvh" => LengthValue::Dvh(value),
            "cqh" => LengthValue::Cqh(value),
            "vi" => LengthValue::Vi(value),
            "svi" => LengthValue::Svi(value),
            "lvi" => LengthValue::Lvi(value),
            "dvi" => LengthValue::Dvi(value),
            "cqi" => LengthValue::Cqi(value),
            "vb" => LengthValue::Vb(value),
            "svb" => LengthValue::Svb(value),
            "lvb" => LengthValue::Lvb(value),
            "dvb" => LengthValue::Dvb(value),
            "cqb" => LengthValue::Cqb(value),
            "vmin" => LengthValue::Vmin(value),
            "svmin" => LengthValue::Svmin(value),
            "lvmin" => LengthValue::Lvmin(value),
            "dvmin" => LengthValue::Dvmin(value),
            "cqmin" => LengthValue::Cqmin(value),
            "vmax" => LengthValue::Vmax(value),
            "svmax" => LengthValue::Svmax(value),
            "lvmax" => LengthValue::Lvmax(value),
            "dvmax" => LengthValue::Dvmax(value),
            "cqmax" => LengthValue::Cqmax(value),
            _ => decode_owned(obj)?,
        });
    }
    decode_owned(obj)
}

fn encode_angle<'py>(py: Python<'py>, angle: &Angle) -> PyResult<Bound<'py, PyAny>> {
    let (value, unit) = match angle {
        Angle::Deg(v) => (*v, "deg"),
        Angle::Rad(v) => (*v, "rad"),
        Angle::Grad(v) => (*v, "grad"),
        Angle::Turn(v) => (*v, "turn"),
    };
    crate::ast_codec::encode_scalar(py, value, unit)
}

fn decode_angle(obj: &Bound<'_, PyAny>) -> PyResult<Angle> {
    if let Some((value, unit)) = crate::ast_codec::scalar_parts(obj)? {
        return Ok(match unit.as_str() {
            "deg" => Angle::Deg(value),
            "rad" => Angle::Rad(value),
            "grad" => Angle::Grad(value),
            "turn" => Angle::Turn(value),
            _ => decode_owned(obj)?,
        });
    }
    decode_owned(obj)
}

fn encode_time<'py>(py: Python<'py>, time: &Time) -> PyResult<Bound<'py, PyAny>> {
    let (value, unit) = match time {
        Time::Seconds(v) => (*v, "s"),
        Time::Milliseconds(v) => (*v, "ms"),
    };
    crate::ast_codec::encode_scalar(py, value, unit)
}

fn decode_time(obj: &Bound<'_, PyAny>) -> PyResult<Time> {
    if let Some((value, unit)) = crate::ast_codec::scalar_parts(obj)? {
        return Ok(match unit.as_str() {
            "s" | "seconds" => Time::Seconds(value),
            "ms" | "milliseconds" => Time::Milliseconds(value),
            _ => decode_owned(obj)?,
        });
    }
    decode_owned(obj)
}

fn encode_resolution<'py>(py: Python<'py>, resolution: &Resolution) -> PyResult<Bound<'py, PyAny>> {
    let (value, unit) = match resolution {
        Resolution::Dpi(v) => (*v, "dpi"),
        Resolution::Dpcm(v) => (*v, "dpcm"),
        Resolution::Dppx(v) => (*v, "dppx"),
    };
    crate::ast_codec::encode_scalar(py, value, unit)
}

fn decode_resolution(obj: &Bound<'_, PyAny>) -> PyResult<Resolution> {
    if let Some((value, unit)) = crate::ast_codec::scalar_parts(obj)? {
        return Ok(match unit.as_str() {
            "dpi" => Resolution::Dpi(value),
            "dpcm" => Resolution::Dpcm(value),
            "dppx" | "x" => Resolution::Dppx(value),
            _ => decode_owned(obj)?,
        });
    }
    decode_owned(obj)
}

fn visit_owned_leaf<T, F>(engine: &PyVisitorEngine, value: &mut T, get: F) -> PyResult<()>
where
    T: Serialize + DeserializeOwned,
    F: Fn(&PyVisitorEngine) -> Option<&Callback>,
{
    Python::attach(|py| {
        let result = if engine.is_composed() {
            apply_simple_composed(py, &engine.composed, value, |engine, item| {
                call_leaf(py, get(engine), item)
            })?
        } else if let Some(cb) = get(engine) {
            let item = crate::ast_lazy::lazy_arg(py, value)?.into_any();
            let result = call_cb(py, cb, &item)?;
            crate::ast_lazy::finish_lazy(&item, result)?
        } else {
            None
        };
        if let Some(result) = result {
            *value = decode_owned(&result)?;
        }
        Ok(())
    })
}

fn maybe_replace_image(
    engine: &PyVisitorEngine,
    image: &mut Image<'_>,
    stage: VisitStage,
) -> PyResult<()> {
    Python::attach(|py| {
        if !wants_image(engine, stage) {
            return Ok(());
        }
        let result = if engine.is_composed() {
            apply_simple_composed(py, &engine.composed, image, |engine, item| {
                call_stage_cb(py, engine.image.for_stage(stage), item)
            })?
        } else {
            let item = crate::ast_lazy::lazy_arg(py, image)?.into_any();
            let result = call_stage_cb(py, engine.image.for_stage(stage), &item)?;
            crate::ast_lazy::finish_lazy(&item, result)?
        };
        if let Some(result) = result {
            *image = adopt(decode_ast!(&result, Image<'_>)?);
        }
        Ok(())
    })
}

fn maybe_replace_supports(
    engine: &PyVisitorEngine,
    condition: &mut SupportsCondition<'_>,
    stage: VisitStage,
) -> PyResult<()> {
    Python::attach(|py| {
        if !wants_supports(engine, stage) {
            return Ok(());
        }
        let result = if engine.is_composed() {
            apply_simple_composed(py, &engine.composed, condition, |engine, item| {
                call_stage_cb(py, engine.supports_condition.for_stage(stage), item)
            })?
        } else {
            call_stage_cb(
                py,
                engine.supports_condition.for_stage(stage),
                &to_python(py, condition)?,
            )?
        };
        if let Some(result) = result {
            *condition = adopt(decode_ast!(&result, SupportsCondition<'_>)?);
        }
        Ok(())
    })
}

fn maybe_replace_stylesheet<'i, 'o>(
    engine: &PyVisitorEngine,
    stylesheet: &mut StyleSheet<'i, 'o, AtRule<'i>>,
    stage: VisitStage,
) -> PyResult<()> {
    Python::attach(|py| {
        if !wants_stylesheet(engine, stage) {
            return Ok(());
        }
        let result = if engine.is_composed() {
            apply_simple_composed(py, &engine.composed, stylesheet, |engine, item| {
                call_stage_cb(py, engine.stylesheet.for_stage(stage), item)
            })?
        } else {
            let item = crate::ast_lazy::lazy_arg(py, stylesheet)?.into_any();
            let result = call_stage_cb(py, engine.stylesheet.for_stage(stage), &item)?;
            crate::ast_lazy::finish_lazy(&item, result)?
        };
        if let Some(result) = result {
            if let Some(rules) = node_get(&result, "rules") {
                let decoded = decode_ast!(&rules, CssRuleList<'_, AtRule<'_>>)?;
                stylesheet.rules = adopt(decoded);
            }
        }
        Ok(())
    })
}

fn media_exit<'i>(
    engine: &mut PyVisitorEngine,
    media: &mut MediaList<'i>,
    i: usize,
) -> PyResult<()> {
    if i >= media.media_queries.len() || !wants_media(engine, VisitStage::Exit) {
        return Ok(());
    }
    let replacement: Option<ValueOrVec<MediaQuery<'i>>> = Python::attach(
        |py| -> PyResult<Option<ValueOrVec<MediaQuery<'i>>>> {
            let item = to_python(py, &media.media_queries[i])?;
            let result = if engine.is_composed() {
                apply_composed_list(py, &engine.composed, item, |engine, item| {
                    call_stage_cb(py, engine.media_query.for_stage(VisitStage::Exit), item)
                })?
            } else {
                call_stage_cb(py, engine.media_query.for_stage(VisitStage::Exit), &item)?
            };
            match result {
                Some(obj) => {
                    let decoded = decode_list_or_ast!(&obj, MediaQuery<'_>, false)?;
                    Ok(Some(match decoded {
                        ValueOrVec::Value(v) => ValueOrVec::Value(adopt(v)),
                        ValueOrVec::Vec(v) => ValueOrVec::Vec(v.into_iter().map(adopt).collect()),
                    }))
                }
                None => Ok(None),
            }
        },
    )?;
    match replacement {
        Some(ValueOrVec::Value(v)) => media.media_queries[i] = v,
        Some(ValueOrVec::Vec(items)) => {
            if items.is_empty() {
                media.media_queries.remove(i);
            } else {
                media.media_queries.splice(i..i + 1, items);
            }
        }
        None => {}
    }
    Ok(())
}

fn replace_media_env(
    engine: &PyVisitorEngine,
    value: &mut MediaFeatureValue<'_>,
    stage: VisitStage,
) -> PyResult<()> {
    Python::attach(|py| {
        let env_var = match value {
            MediaFeatureValue::Env(env) => env,
            _ => return Ok(()),
        };
        if !wants_tokens(engine, stage) {
            return Ok(());
        }
        let payload = to_python(py, env_var)?;
        let result = if engine.is_composed() {
            apply_composed_list(py, &engine.composed, payload, |engine, item| {
                call_named_or_generic(
                    py,
                    engine.env.for_stage(stage),
                    engine.env_fallback.for_stage(stage),
                    item,
                    env_name_from_py(item),
                )
            })?
        } else {
            call_named_or_generic(
                py,
                engine.env.for_stage(stage),
                engine.env_fallback.for_stage(stage),
                &payload,
                Some(env_var.name.name().to_string()),
            )?
        };
        let Some(result) = result else {
            return Ok(());
        };
        let decoded = decode_tokens(&result)?;
        let token = match decoded {
            ValueOrVec::Value(v) => v,
            ValueOrVec::Vec(mut v) if v.len() == 1 => v.remove(0),
            _ => {
                return Err(PyValueError::new_err(
                    "environment variable visitor in a media query must return a single value",
                ))
            }
        };
        match token {
            TokenOrValue::Length(l) => *value = MediaFeatureValue::Length(Length::Value(l)),
            TokenOrValue::Resolution(r) => *value = MediaFeatureValue::Resolution(r),
            TokenOrValue::Token(Token::Number { value: n, .. }) => {
                *value = MediaFeatureValue::Number(n)
            }
            TokenOrValue::Token(Token::Ident(ident)) => {
                *value = MediaFeatureValue::Ident(Ident(adopt(ident)))
            }
            other => {
                return Err(PyValueError::new_err(format!(
                    "invalid environment value in media query: {other:?}"
                )))
            }
        }
        Ok(())
    })
}

pub fn resolve_visitor<'py>(
    py: Python<'py>,
    visitor: Option<&Bound<'py, PyAny>>,
) -> PyResult<(Option<PyVisitorEngine>, Option<Py<PyVisitorContext>>)> {
    let Some(visitor) = visitor else {
        return Ok((None, None));
    };

    if visitor.is_instance_of::<PyVisitorContext>() {
        let ctx = visitor.cast::<PyVisitorContext>()?;
        let inner = ctx.borrow().visitor.as_ref().map(|v| v.bind(py).clone());
        let engine = if let Some(inner) = inner {
            Some(PyVisitorEngine::from_python(py, &inner)?)
        } else {
            None
        };
        return Ok((engine, Some(ctx.clone().unbind())));
    }

    if visitor.is_callable() && !looks_like_visitor_object(visitor)? {
        let ctx = Py::new(py, PyVisitorContext::new(None))?;
        let produced = visitor.call1((ctx.bind(py),))?;
        let engine = PyVisitorEngine::from_python(py, &produced)?;
        return Ok((Some(engine), Some(ctx)));
    }

    Ok((Some(PyVisitorEngine::from_python(py, visitor)?), None))
}

fn looks_like_visitor_object(obj: &Bound<'_, PyAny>) -> PyResult<bool> {
    if obj.cast::<PyDict>().is_ok()
        || obj.is_instance_of::<PyVisitorBase>()
        || obj.is_instance_of::<PyComposedVisitor>()
        || obj.is_instance_of::<PyVisitorContext>()
    {
        return Ok(true);
    }
    const KEYS: &[&str] = &[
        "visit_length",
        "visit_rule",
        "visit_property",
        "Length",
        "Rule",
        "Property",
        "Declaration",
        "rules",
        "properties",
        "functions",
        "tokens",
        "environment_variables",
    ];
    for key in KEYS {
        if lookup_attr(obj, key)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

#[pyfunction]
#[pyo3(signature = (visitors))]
pub fn compose_visitors(py: Python<'_>, visitors: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let items: Vec<Bound<PyAny>> = visitors.try_iter()?.collect::<PyResult<Vec<_>>>()?;
    if items.len() == 1 {
        return Ok(items.into_iter().next().unwrap().unbind());
    }
    let any_callable = items.iter().any(|item| {
        item.is_callable() && looks_like_visitor_object(item).ok() != Some(true)
    });
    if any_callable {
        let factory = PyComposeFactory {
            visitors: items.into_iter().map(|v| v.unbind()).collect(),
        };
        return Ok(Py::new(py, factory)?.into_any());
    }
    let composed = PyComposedVisitor {
        visitors: items.into_iter().map(|v| v.unbind()).collect(),
    };
    Ok(Py::new(py, composed)?.into_any())
}

#[pyclass(name = "ComposeFactory")]
struct PyComposeFactory {
    visitors: Vec<Py<PyAny>>,
}

#[pymethods]
impl PyComposeFactory {
    fn __call__(&self, py: Python<'_>, ctx: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let mut resolved = Vec::new();
        for visitor in &self.visitors {
            let visitor = visitor.bind(py);
            if visitor.is_callable() && !looks_like_visitor_object(visitor)? {
                resolved.push(visitor.call1((ctx.clone(),))?);
            } else {
                resolved.push(visitor.clone());
            }
        }
        let list = PyList::new(py, resolved)?;
        compose_visitors(py, list.into_any())
    }
}

// Keep helper referenced so token_inner is available if needed during debugging.
#[allow(dead_code)]
fn _keep_token_inner<'py, 'i>(py: Python<'py>, value: &TokenOrValue<'i>) -> PyResult<Bound<'py, PyAny>> {
    token_inner(py, value)
}
