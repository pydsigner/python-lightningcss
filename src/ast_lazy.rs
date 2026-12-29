//! Lazy visitor arguments that materialize class trees on first use.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use pyo3::prelude::*;
use serde::Serialize;

type EncodeFn = fn(Python<'_>, usize) -> PyResult<Py<PyAny>>;

#[pyclass(name = "_LazyAst", module = "lightningcss")]
pub struct LazyAst {
    ptr: usize,
    encode: EncodeFn,
    value: Mutex<Option<Py<PyAny>>>,
    accessed: AtomicBool,
}

impl LazyAst {
    fn materialize<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.accessed.store(true, Ordering::Relaxed);
        let mut slot = self.value.lock().unwrap();
        if let Some(existing) = slot.as_ref() {
            return Ok(existing.bind(py).clone());
        }
        let encoded = (self.encode)(py, self.ptr)?;
        *slot = Some(encoded.clone_ref(py));
        Ok(encoded.into_bound(py))
    }

}

#[pymethods]
impl LazyAst {
    fn __getattr__<'py>(&self, py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
        self.materialize(py)?.getattr(name)
    }

    fn __setattr__(&self, py: Python<'_>, name: &str, value: Bound<'_, PyAny>) -> PyResult<()> {
        self.materialize(py)?.setattr(name, value)
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        Ok(self.materialize(py)?.repr()?.to_string())
    }

    fn __str__(&self, py: Python<'_>) -> PyResult<String> {
        Ok(self.materialize(py)?.str()?.to_string())
    }
}

pub fn lazy_arg<'py, T: Serialize>(
    py: Python<'py>,
    value: &T,
) -> PyResult<Bound<'py, LazyAst>> {
    fn encode<T: Serialize>(py: Python<'_>, ptr: usize) -> PyResult<Py<PyAny>> {
        let value = unsafe { &*(ptr as *const T) };
        Ok(crate::ast_codec::encode(py, value)?.unbind())
    }

    Bound::new(
        py,
        LazyAst {
            ptr: std::ptr::from_ref(value) as usize,
            encode: encode::<T>,
            value: Mutex::new(None),
            accessed: AtomicBool::new(false),
        },
    )
}

pub fn accessed(obj: &Bound<'_, PyAny>) -> bool {
    obj.cast::<LazyAst>()
        .map(|lazy| lazy.borrow().accessed.load(Ordering::Relaxed))
        .unwrap_or(true)
}

pub fn materialize<'py>(obj: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if let Ok(lazy) = obj.cast::<LazyAst>() {
        return lazy.borrow().materialize(obj.py());
    }
    if let Ok(list) = obj.cast::<pyo3::types::PyList>() {
        let py = obj.py();
        let out = pyo3::types::PyList::empty(py);
        for item in list.iter() {
            out.append(materialize(&item)?)?;
        }
        return Ok(out.into_any());
    }
    Ok(obj.clone())
}

pub fn finish_lazy<'py>(
    arg: &Bound<'py, PyAny>,
    result: Option<Bound<'py, PyAny>>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    match result {
        None => {
            if arg.get_refcnt() > 1 {
                materialize(arg)?;
            }
            Ok(None)
        }
        Some(result) if result.is(arg) => {
            // `arg` and `result` are two handles to the same object.
            let retained = arg.get_refcnt() > 2;
            if accessed(arg) {
                Ok(Some(materialize(arg)?))
            } else {
                if retained {
                    materialize(arg)?;
                }
                Ok(None)
            }
        }
        Some(result) => {
            if arg.get_refcnt() > 1 {
                materialize(arg)?;
            }
            Ok(Some(materialize(&result)?))
        }
    }
}
