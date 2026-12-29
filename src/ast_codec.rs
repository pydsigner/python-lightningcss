//! Direct conversion between Lightning CSS AST nodes and visitor classes.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, OnceLock};

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple, PyType};
use serde::de::{self, DeserializeSeed, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{
    self, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant, SerializeTuple,
    SerializeTupleStruct, SerializeTupleVariant,
};
use serde::{Deserialize, Serialize};

static CLASSES: OnceLock<AstClasses> = OnceLock::new();

struct AstClasses {
    scalar: Py<PyType>,
    raw: Py<PyType>,
    url: Py<PyType>,
    property: Py<PyType>,
    ast_node: Py<PyType>,
    node_class: Py<PyAny>,
    object_new: Py<PyAny>,
    key_value: Py<PyString>,
    key_unit: Py<PyString>,
    key_type: Py<PyString>,
    key_raw: Py<PyString>,
    cache: Mutex<HashMap<String, Py<PyType>>>,
}

pub fn init(module: &Bound<'_, PyModule>) -> PyResult<()> {
    if CLASSES.get().is_some() {
        return Ok(());
    }
    let classes = AstClasses {
        scalar: module.getattr("Scalar")?.cast_into::<PyType>()?.unbind(),
        raw: module.getattr("Raw")?.cast_into::<PyType>()?.unbind(),
        url: module.getattr("Url")?.cast_into::<PyType>()?.unbind(),
        property: module.getattr("Property")?.cast_into::<PyType>()?.unbind(),
        ast_node: module.getattr("AstNode")?.cast_into::<PyType>()?.unbind(),
        node_class: module.getattr("node_class")?.unbind(),
        object_new: module
            .py()
            .import("builtins")?
            .getattr("object")?
            .getattr("__new__")?
            .unbind(),
        key_value: PyString::new(module.py(), "value").unbind(),
        key_unit: PyString::new(module.py(), "unit").unbind(),
        key_type: PyString::new(module.py(), "type").unbind(),
        key_raw: PyString::new(module.py(), "raw").unbind(),
        cache: Mutex::new(HashMap::new()),
    };
    let _ = CLASSES.set(classes);
    Ok(())
}

fn classes() -> PyResult<&'static AstClasses> {
    CLASSES
        .get()
        .ok_or_else(|| PyValueError::new_err("AST classes are not initialized"))
}

pub fn encode<'py, T: Serialize>(py: Python<'py>, value: &T) -> PyResult<Bound<'py, PyAny>> {
    value
        .serialize(ClassSerializer { py })
        .map_err(|e| PyValueError::new_err(format!("Failed to convert AST to Python: {e}")))
}

pub fn decode<'a, 'py, T>(obj: &'a Bound<'py, PyAny>) -> PyResult<T>
where
    T: Deserialize<'a>,
{
    T::deserialize(&mut ClassDeserializer { input: obj }).map_err(|e| {
        PyValueError::new_err(format!("Failed to convert visitor return value: {e}"))
    })
}

pub fn tagged<'py>(
    py: Python<'py>,
    key: &str,
    kind: &str,
    value: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    materialize(
        py,
        vec![
            (key.to_string(), PyString::new(py, kind).into_any()),
            ("value".to_string(), value),
        ],
    )
}

pub fn property<'py>(
    py: Python<'py>,
    name: &str,
    value: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    materialize(
        py,
        vec![
            (
                "property".to_string(),
                PyString::new(py, name).into_any(),
            ),
            ("value".to_string(), value),
        ],
    )
}

pub fn raw_css(obj: &Bound<'_, PyAny>) -> PyResult<Option<String>> {
    if is_instance(obj, |c| &c.raw)? {
        return Ok(Some(obj.getattr("css")?.extract()?));
    }
    if let Ok(dict) = obj.cast::<PyDict>() {
        if let Some(raw) = dict.get_item("raw")? {
            if dict.get_item("type")?.is_none() && dict.get_item("property")?.is_none() {
                return Ok(Some(raw.extract()?));
            }
        }
    }
    Ok(None)
}

fn is_instance(obj: &Bound<'_, PyAny>, pick: fn(&AstClasses) -> &Py<PyType>) -> PyResult<bool> {
    let classes = classes()?;
    obj.is_instance(pick(classes).bind(obj.py()))
}

fn class_name(kind: &str) -> String {
    match kind {
        "class" => "ClassSelector".into(),
        "id" => "IdSelector".into(),
        "length-percentage" => "LengthPercentage".into(),
        "dashed-ident" => "DashedIdent".into(),
        "custom-ident" => "CustomIdent".into(),
        other => other
            .replace('_', "-")
            .split('-')
            .filter(|part| !part.is_empty())
            .map(|part| {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            })
            .collect(),
    }
}

fn node_class<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyType>> {
    let classes = classes()?;
    if let Some(cached) = classes.cache.lock().unwrap().get(name) {
        return Ok(cached.bind(py).clone());
    }
    let class = classes
        .node_class
        .bind(py)
        .call1((name,))?
        .cast_into::<PyType>()?;
    classes
        .cache
        .lock()
        .unwrap()
        .insert(name.to_string(), class.clone().unbind());
    Ok(class)
}

fn new_node<'py>(
    py: Python<'py>,
    class: &Bound<'py, PyType>,
    fields: &[(String, Bound<'py, PyAny>)],
) -> PyResult<Bound<'py, PyAny>> {
    let obj = classes()?.object_new.bind(py).call1((class,))?;
    let dict = obj.getattr("__dict__")?;
    let dict = dict.cast::<PyDict>().map_err(|e| {
        PyValueError::new_err(format!("AST node is missing __dict__: {e}"))
    })?;
    for (key, value) in fields {
        dict.set_item(key.as_str(), value)?;
    }
    Ok(obj)
}

pub fn encode_scalar<'py>(
    py: Python<'py>,
    value: f32,
    unit: &str,
) -> PyResult<Bound<'py, PyAny>> {
    new_scalar(py, &PyFloat::new(py, value as f64).into_any(), unit)
}

pub fn scalar_parts(obj: &Bound<'_, PyAny>) -> PyResult<Option<(f32, String)>> {
    if is_instance(obj, |c| &c.scalar)? {
        return Ok(Some((
            number_f32(&obj.getattr("value")?)?,
            obj.getattr("unit")?.extract()?,
        )));
    }
    if let Ok(dict) = obj.cast::<PyDict>() {
        if let (Some(unit), Some(value)) = (dict.get_item("unit")?, dict.get_item("value")?) {
            if dict.get_item("type")?.is_none() {
                return Ok(Some((number_f32(&value)?, unit.extract()?)));
            }
        }
        if let (Some(kind), Some(value)) = (dict.get_item("type")?, dict.get_item("value")?) {
            if value.extract::<f32>().is_ok() || value.extract::<i64>().is_ok() {
                return Ok(Some((number_f32(&value)?, kind.extract()?)));
            }
        }
    }
    Ok(None)
}

fn number_f32(obj: &Bound<'_, PyAny>) -> PyResult<f32> {
    if let Ok(v) = obj.extract::<f32>() {
        Ok(v)
    } else if let Ok(v) = obj.extract::<i64>() {
        Ok(v as f32)
    } else {
        Err(PyValueError::new_err(format!(
            "expected a number, got {}",
            obj.get_type()
        )))
    }
}

fn new_scalar<'py>(
    py: Python<'py>,
    value: &Bound<'py, PyAny>,
    unit: &str,
) -> PyResult<Bound<'py, PyAny>> {
    new_node(
        py,
        classes()?.scalar.bind(py),
        &[
            ("value".to_string(), value.clone()),
            ("unit".to_string(), PyString::new(py, unit).into_any()),
        ],
    )
}

fn field<'a, 'py>(
    fields: &'a [(String, Bound<'py, PyAny>)],
    name: &str,
) -> Option<&'a Bound<'py, PyAny>> {
    fields.iter().find(|(key, _)| key == name).map(|(_, value)| value)
}

fn field_str(fields: &[(String, Bound<'_, PyAny>)], name: &str) -> Option<String> {
    field(fields, name).and_then(|value| value.extract::<String>().ok())
}

fn is_number(value: &Bound<'_, PyAny>) -> bool {
    (value.is_instance_of::<PyFloat>() || value.extract::<i64>().is_ok())
        && !value.is_instance_of::<PyBool>()
}

fn angle_or_resolution(unit: &str) -> bool {
    matches!(unit, "deg" | "rad" | "grad" | "turn" | "dpi" | "dpcm" | "dppx" | "x")
}

fn time_display(kind: &str) -> Option<&'static str> {
    match kind {
        "seconds" => Some("s"),
        "milliseconds" => Some("ms"),
        _ => None,
    }
}

fn materialize<'py>(
    py: Python<'py>,
    fields: Vec<(String, Bound<'py, PyAny>)>,
) -> PyResult<Bound<'py, PyAny>> {
    let classes = classes()?;
    if fields.len() == 2 {
        if let (Some(unit), Some(value)) = (field_str(&fields, "unit"), field(&fields, "value")) {
            if is_number(value) {
                return new_scalar(py, value, &unit);
            }
        }
        if let (Some(kind), Some(value)) = (field_str(&fields, "type"), field(&fields, "value")) {
            if is_number(value) {
                if angle_or_resolution(&kind) {
                    return new_scalar(py, value, &kind);
                }
                if let Some(unit) = time_display(&kind) {
                    return new_scalar(py, value, unit);
                }
            }
        }
    }

    if field(&fields, "property").is_some()
        && field(&fields, "value").is_some()
        && field(&fields, "type").is_none()
    {
        return new_node(py, classes.property.bind(py), &fields);
    }

    if field(&fields, "url").is_some()
        && field(&fields, "type").is_none()
        && field(&fields, "property").is_none()
    {
        return new_node(py, classes.url.bind(py), &fields);
    }

    if let Some(kind) = field_str(&fields, "type") {
        let class = node_class(py, &class_name(&kind))?;
        return new_node(py, &class, &fields);
    }

    if field(&fields, "rules").is_some() && field(&fields, "sources").is_some() {
        return new_node(py, &node_class(py, "StyleSheet")?, &fields);
    }
    if field(&fields, "selectors").is_some() && field(&fields, "declarations").is_some() {
        return new_node(py, &node_class(py, "StyleRule")?, &fields);
    }
    if field(&fields, "declarations").is_some() && field(&fields, "importantDeclarations").is_some()
    {
        return new_node(py, &node_class(py, "DeclarationBlock")?, &fields);
    }

    new_node(py, classes.ast_node.bind(py), &fields)
}

#[derive(Debug)]
struct CodecError(String);

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CodecError {}

impl ser::Error for CodecError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

impl de::Error for CodecError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

impl From<PyErr> for CodecError {
    fn from(err: PyErr) -> Self {
        Self(err.to_string())
    }
}

struct ClassSerializer<'py> {
    py: Python<'py>,
}

impl<'py> ClassSerializer<'py> {
    fn py_err<T>(result: PyResult<T>) -> Result<T, CodecError> {
        result.map_err(CodecError::from)
    }
}

impl<'py> ser::Serializer for ClassSerializer<'py> {
    type Ok = Bound<'py, PyAny>;
    type Error = CodecError;
    type SerializeSeq = SeqSerializer<'py>;
    type SerializeTuple = SeqSerializer<'py>;
    type SerializeTupleStruct = SeqSerializer<'py>;
    type SerializeTupleVariant = TupleVariantSerializer<'py>;
    type SerializeMap = MapSerializer<'py>;
    type SerializeStruct = MapSerializer<'py>;
    type SerializeStructVariant = StructVariantSerializer<'py>;

    fn serialize_bool(self, v: bool) -> Result<Self::Ok, Self::Error> {
        Ok(v.into_pyobject(self.py).unwrap().to_owned().into_any())
    }
    fn serialize_i8(self, v: i8) -> Result<Self::Ok, Self::Error> {
        self.serialize_i64(v.into())
    }
    fn serialize_i16(self, v: i16) -> Result<Self::Ok, Self::Error> {
        self.serialize_i64(v.into())
    }
    fn serialize_i32(self, v: i32) -> Result<Self::Ok, Self::Error> {
        self.serialize_i64(v.into())
    }
    fn serialize_i64(self, v: i64) -> Result<Self::Ok, Self::Error> {
        Ok(v.into_pyobject(self.py).unwrap().into_any())
    }
    fn serialize_u8(self, v: u8) -> Result<Self::Ok, Self::Error> {
        self.serialize_u64(v.into())
    }
    fn serialize_u16(self, v: u16) -> Result<Self::Ok, Self::Error> {
        self.serialize_u64(v.into())
    }
    fn serialize_u32(self, v: u32) -> Result<Self::Ok, Self::Error> {
        self.serialize_u64(v.into())
    }
    fn serialize_u64(self, v: u64) -> Result<Self::Ok, Self::Error> {
        Ok(v.into_pyobject(self.py).unwrap().into_any())
    }
    fn serialize_f32(self, v: f32) -> Result<Self::Ok, Self::Error> {
        self.serialize_f64(v.into())
    }
    fn serialize_f64(self, v: f64) -> Result<Self::Ok, Self::Error> {
        Ok(PyFloat::new(self.py, v).into_any())
    }
    fn serialize_char(self, v: char) -> Result<Self::Ok, Self::Error> {
        self.serialize_str(&v.to_string())
    }
    fn serialize_str(self, v: &str) -> Result<Self::Ok, Self::Error> {
        Ok(PyString::new(self.py, v).into_any())
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<Self::Ok, Self::Error> {
        Ok(pyo3::types::PyBytes::new(self.py, v).into_any())
    }
    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        Ok(self.py.None().into_bound(self.py))
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        self.serialize_none()
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<Self::Ok, Self::Error> {
        self.serialize_none()
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        let mut map = self.serialize_map(Some(1))?;
        map.serialize_entry(variant, value)?;
        SerializeMap::end(map)
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Ok(SeqSerializer {
            py: self.py,
            items: Vec::with_capacity(len.unwrap_or(0)),
            tuple: false,
        })
    }
    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Ok(SeqSerializer {
            py: self.py,
            items: Vec::with_capacity(len),
            tuple: true,
        })
    }
    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        self.serialize_tuple(len)
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Ok(TupleVariantSerializer {
            variant,
            inner: self.serialize_tuple(len)?,
        })
    }
    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Ok(MapSerializer {
            py: self.py,
            fields: Vec::with_capacity(len.unwrap_or(0)),
            pending_key: None,
        })
    }
    fn serialize_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Ok(StructVariantSerializer {
            variant,
            inner: MapSerializer {
                py: self.py,
                fields: Vec::with_capacity(len),
                pending_key: None,
            },
        })
    }
}

struct SeqSerializer<'py> {
    py: Python<'py>,
    items: Vec<Bound<'py, PyAny>>,
    tuple: bool,
}

impl<'py> SeqSerializer<'py> {
    fn push<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), CodecError> {
        self.items.push(value.serialize(ClassSerializer { py: self.py })?);
        Ok(())
    }

    fn finish(self) -> Result<Bound<'py, PyAny>, CodecError> {
        if self.tuple {
            Ok(ClassSerializer::py_err(PyTuple::new(self.py, self.items))?.into_any())
        } else {
            Ok(ClassSerializer::py_err(PyList::new(self.py, self.items))?.into_any())
        }
    }
}

impl<'py> SerializeSeq for SeqSerializer<'py> {
    type Ok = Bound<'py, PyAny>;
    type Error = CodecError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.push(value)
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.finish()
    }
}

impl<'py> SerializeTuple for SeqSerializer<'py> {
    type Ok = Bound<'py, PyAny>;
    type Error = CodecError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.push(value)
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.finish()
    }
}

impl<'py> SerializeTupleStruct for SeqSerializer<'py> {
    type Ok = Bound<'py, PyAny>;
    type Error = CodecError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.push(value)
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.finish()
    }
}

struct TupleVariantSerializer<'py> {
    variant: &'static str,
    inner: SeqSerializer<'py>,
}

impl<'py> SerializeTupleVariant for TupleVariantSerializer<'py> {
    type Ok = Bound<'py, PyAny>;
    type Error = CodecError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.inner.push(value)
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        let py = self.inner.py;
        let value = self.inner.finish()?;
        ClassSerializer::py_err(materialize(
            py,
            vec![(self.variant.to_string(), value)],
        ))
    }
}

struct MapSerializer<'py> {
    py: Python<'py>,
    fields: Vec<(String, Bound<'py, PyAny>)>,
    pending_key: Option<String>,
}

impl<'py> SerializeMap for MapSerializer<'py> {
    type Ok = Bound<'py, PyAny>;
    type Error = CodecError;

    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        let key = key.serialize(ClassSerializer { py: self.py })?;
        self.pending_key = Some(
            key.extract::<String>()
                .map_err(|e| CodecError(e.to_string()))?,
        );
        Ok(())
    }

    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        let key = self
            .pending_key
            .take()
            .ok_or_else(|| CodecError("map value serialized before key".into()))?;
        let value = value.serialize(ClassSerializer { py: self.py })?;
        self.fields.push((key, value));
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        ClassSerializer::py_err(materialize(self.py, self.fields))
    }
}

impl<'py> SerializeStruct for MapSerializer<'py> {
    type Ok = Bound<'py, PyAny>;
    type Error = CodecError;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        let value = value.serialize(ClassSerializer { py: self.py })?;
        self.fields.push((key.to_string(), value));
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        ClassSerializer::py_err(materialize(self.py, self.fields))
    }
}

struct StructVariantSerializer<'py> {
    variant: &'static str,
    inner: MapSerializer<'py>,
}

impl<'py> SerializeStructVariant for StructVariantSerializer<'py> {
    type Ok = Bound<'py, PyAny>;
    type Error = CodecError;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        SerializeStruct::serialize_field(&mut self.inner, key, value)
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        let py = self.inner.py;
        let value = SerializeStruct::end(self.inner)?;
        ClassSerializer::py_err(materialize(
            py,
            vec![(self.variant.to_string(), value)],
        ))
    }
}

struct ClassDeserializer<'a, 'py> {
    input: &'a Bound<'py, PyAny>,
}

impl<'a, 'py> ClassDeserializer<'a, 'py> {
    fn fields(&self) -> Result<Vec<(Bound<'py, PyAny>, Bound<'py, PyAny>)>, CodecError> {
        let obj = self.input;
        let py = obj.py();
        let classes = classes().map_err(CodecError::from)?;
        if is_instance(obj, |c| &c.scalar).map_err(CodecError::from)? {
            let unit: String = obj.getattr("unit")?.extract()?;
            let value = obj.getattr("value")?;
            let mut fields = vec![
                (classes.key_value.bind(py).clone().into_any(), value),
                (
                    classes.key_unit.bind(py).clone().into_any(),
                    PyString::new(py, &unit).into_any(),
                ),
            ];
            let kind = match unit.as_str() {
                "s" => "seconds",
                "ms" => "milliseconds",
                other => other,
            };
            fields.push((
                classes.key_type.bind(py).clone().into_any(),
                PyString::new(py, kind).into_any(),
            ));
            return Ok(fields);
        }
        if is_instance(obj, |c| &c.raw).map_err(CodecError::from)? {
            return Ok(vec![(
                classes.key_raw.bind(py).clone().into_any(),
                obj.getattr("css")?,
            )]);
        }
        if let Ok(dict) = obj.cast::<PyDict>() {
            let mut fields = Vec::with_capacity(dict.len());
            for (key, value) in dict.iter() {
                fields.push((key, value));
            }
            return Ok(fields);
        }
        if is_instance(obj, |c| &c.ast_node).map_err(CodecError::from)?
            || obj.hasattr("__dict__")?
        {
            let dict = obj.getattr("__dict__")?;
            let dict = dict
                .cast::<PyDict>()
                .map_err(|e| CodecError(e.to_string()))?;
            let mut fields = Vec::with_capacity(dict.len());
            for (key, value) in dict.iter() {
                let skip = key
                    .cast::<PyString>()
                    .ok()
                    .and_then(|name| name.to_cow().ok())
                    .is_some_and(|name| name.starts_with('_'));
                if !skip {
                    fields.push((key, value));
                }
            }
            return Ok(fields);
        }
        Err(CodecError(format!(
            "expected an AST class, got {}",
            obj.get_type()
        )))
    }
}

impl<'de, 'a, 'py> de::Deserializer<'de> for &'a mut ClassDeserializer<'a, 'py> {
    type Error = CodecError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        let obj = self.input;
        if obj.is_none() {
            visitor.visit_unit()
        } else if obj.is_instance_of::<PyBool>() {
            visitor.visit_bool(obj.is_truthy()?)
        } else if obj.cast::<PyInt>().is_ok() {
            visitor.visit_i64(obj.extract()?)
        } else if obj.is_instance_of::<PyFloat>() {
            visitor.visit_f64(obj.extract()?)
        } else if obj.is_instance_of::<PyString>() {
            visitor.visit_string(obj.extract()?)
        } else if obj.is_instance_of::<PyList>() || obj.is_instance_of::<PyTuple>() {
            self.deserialize_seq(visitor)
        } else {
            self.deserialize_map(visitor)
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_bool(self.input.is_truthy()?)
    }
    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_i8(self.input.extract()?)
    }
    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_i16(self.input.extract()?)
    }
    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_i32(self.input.extract()?)
    }
    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_i64(self.input.extract()?)
    }
    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_u8(self.input.extract()?)
    }
    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_u16(self.input.extract()?)
    }
    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_u32(self.input.extract()?)
    }
    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_u64(self.input.extract()?)
    }
    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_f32(number_f64(self.input)? as f32)
    }
    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_f64(number_f64(self.input)?)
    }
    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        let s: String = self.input.extract()?;
        let mut chars = s.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => visitor.visit_char(c),
            _ => Err(CodecError("expected a single character".into())),
        }
    }
    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_string(self.input.extract()?)
    }
    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_str(visitor)
    }
    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        let bytes: Vec<u8> = self.input.extract()?;
        visitor.visit_byte_buf(bytes)
    }
    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_bytes(visitor)
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.input.is_none() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }
    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.input.is_none() {
            visitor.visit_unit()
        } else {
            Err(CodecError("expected None".into()))
        }
    }
    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_unit(visitor)
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_seq(SeqDeserializer {
            input: self.input,
            index: 0,
        })
    }
    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }
    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }
    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_map(ClassMapAccess {
            fields: self.fields()?,
            index: 0,
        })
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_map(visitor)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        if let Ok(s) = self.input.extract::<String>() {
            return visitor.visit_enum(s.into_deserializer());
        }
        let fields = self.fields()?;
        if fields.len() == 1 {
            let (key, value) = &fields[0];
            let variant: String = key.extract()?;
            return visitor.visit_enum(EnumAccess {
                variant,
                value: value.clone(),
            });
        }
        // Internally tagged enums are normally deserialized through maps, but
        // some serde paths still ask for an enum. Expose the type tag.
        if let Some((_, value)) = fields.iter().find(|(key, _)| {
            key.extract::<String>().ok().as_deref() == Some("type")
                || key.extract::<String>().ok().as_deref() == Some("unit")
                || key.extract::<String>().ok().as_deref() == Some("property")
        }) {
            let variant: String = value.extract()?;
            return visitor.visit_enum(InternallyTagged {
                variant,
                fields,
            });
        }
        Err(CodecError("expected an enum value".into()))
    }
    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_str(visitor)
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }
}

fn number_f64(obj: &Bound<'_, PyAny>) -> Result<f64, CodecError> {
    if let Ok(v) = obj.extract::<f64>() {
        Ok(v)
    } else {
        Err(CodecError(format!("expected a number, got {}", obj.get_type())))
    }
}

struct SeqDeserializer<'a, 'py> {
    input: &'a Bound<'py, PyAny>,
    index: usize,
}

impl<'de, 'a, 'py> SeqAccess<'de> for SeqDeserializer<'a, 'py> {
    type Error = CodecError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Self::Error> {
        let len = self.input.len()?;
        if self.index >= len {
            return Ok(None);
        }
        let item = self.input.get_item(self.index)?;
        self.index += 1;
        seed.deserialize(&mut ClassDeserializer { input: &item })
            .map(Some)
    }
}

struct ClassMapAccess<'py> {
    fields: Vec<(Bound<'py, PyAny>, Bound<'py, PyAny>)>,
    index: usize,
}

impl<'de, 'py> MapAccess<'de> for ClassMapAccess<'py> {
    type Error = CodecError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        if self.index >= self.fields.len() {
            return Ok(None);
        }
        let key = self.fields[self.index].0.clone();
        seed.deserialize(&mut ClassDeserializer { input: &key })
            .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, Self::Error> {
        let value = self.fields[self.index].1.clone();
        self.index += 1;
        seed.deserialize(&mut ClassDeserializer { input: &value })
    }
}

struct EnumAccess<'py> {
    variant: String,
    value: Bound<'py, PyAny>,
}

impl<'de, 'py> de::EnumAccess<'de> for EnumAccess<'py> {
    type Error = CodecError;
    type Variant = VariantAccess<'py>;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), Self::Error> {
        let variant = seed.deserialize(
            de::value::StringDeserializer::<CodecError>::new(self.variant),
        )?;
        Ok((variant, VariantAccess { value: self.value }))
    }
}

struct VariantAccess<'py> {
    value: Bound<'py, PyAny>,
}

impl<'de, 'py> de::VariantAccess<'de> for VariantAccess<'py> {
    type Error = CodecError;

    fn unit_variant(self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Self::Error> {
        seed.deserialize(&mut ClassDeserializer { input: &self.value })
    }
    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        de::Deserializer::deserialize_seq(&mut ClassDeserializer { input: &self.value }, visitor)
    }
    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        de::Deserializer::deserialize_map(&mut ClassDeserializer { input: &self.value }, visitor)
    }
}

struct InternallyTagged<'py> {
    variant: String,
    fields: Vec<(Bound<'py, PyAny>, Bound<'py, PyAny>)>,
}

impl<'de, 'py> de::EnumAccess<'de> for InternallyTagged<'py> {
    type Error = CodecError;
    type Variant = InternallyTaggedVariant<'py>;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), Self::Error> {
        let variant = seed.deserialize(
            self.variant.into_deserializer() as de::value::StringDeserializer<CodecError>,
        )?;
        Ok((
            variant,
            InternallyTaggedVariant {
                fields: self.fields,
            },
        ))
    }
}

struct InternallyTaggedVariant<'py> {
    fields: Vec<(Bound<'py, PyAny>, Bound<'py, PyAny>)>,
}

impl<'de, 'py> de::VariantAccess<'de> for InternallyTaggedVariant<'py> {
    type Error = CodecError;

    fn unit_variant(self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Self::Error> {
        let value = self
            .fields
            .iter()
            .find(|(key, _)| key.extract::<String>().ok().as_deref() == Some("value"))
            .map(|(_, value)| value.clone())
            .ok_or_else(|| CodecError("internally tagged variant is missing value".into()))?;
        seed.deserialize(&mut ClassDeserializer { input: &value })
    }
    fn tuple_variant<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.newtype_variant_seed(TupleVisitor { visitor })
    }
    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_map(ClassMapAccess {
            fields: self.fields,
            index: 0,
        })
    }
}

struct TupleVisitor<V> {
    visitor: V,
}

impl<'de, V: Visitor<'de>> DeserializeSeed<'de> for TupleVisitor<V> {
    type Value = V::Value;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(self.visitor)
    }
}
