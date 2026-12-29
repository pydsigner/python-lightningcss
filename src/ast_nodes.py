"""Class-based AST nodes passed to visitors."""

from __future__ import annotations

_ANGLE_UNITS = {"deg", "rad", "grad", "turn"}
_RESOLUTION_UNITS = {"dpi", "dpcm", "dppx", "x"}
_TIME_UNITS = {
    "s": "seconds",
    "ms": "milliseconds",
    "seconds": "seconds",
    "milliseconds": "milliseconds",
}
_TIME_DISPLAY = {"seconds": "s", "milliseconds": "ms"}

_CLASS_NAMES = {
    "class": "ClassSelector",
    "id": "IdSelector",
    "length-percentage": "LengthPercentage",
    "dashed-ident": "DashedIdent",
    "custom-ident": "CustomIdent",
}

_CLASSES: dict[str, type] = {}


class AstNode:
    """Generic visitor AST node. Fields are attributes."""

    def __init__(self, **fields):
        for key, value in fields.items():
            setattr(self, key, value)

    def __eq__(self, other):
        if isinstance(other, AstNode):
            return type(self) is type(other) and _public_fields(self) == _public_fields(other)
        return NotImplemented

    def __repr__(self):
        fields = ", ".join(f"{key}={value!r}" for key, value in _public_fields(self).items())
        return f"{type(self).__name__}({fields})"


class Scalar(AstNode):
    """A numeric CSS value with a unit, such as ``Scalar(12, "px")``."""

    def __init__(self, value, unit):
        self.value = value
        self.unit = unit

    def __repr__(self):
        return f"Scalar({self.value!r}, {self.unit!r})"


class Raw(AstNode):
    """A raw CSS snippet parsed in place of a structured node."""

    def __init__(self, css):
        self.css = css

    def __repr__(self):
        return f"Raw({self.css!r})"


class Url(AstNode):
    def __init__(self, url, loc=None):
        self.url = url
        if loc is not None:
            self.loc = loc

    def __repr__(self):
        if hasattr(self, "loc"):
            return f"Url({self.url!r}, loc={self.loc!r})"
        return f"Url({self.url!r})"


class Property(AstNode):
    def __init__(self, property, value):
        self.property = property
        self.value = value

    def __repr__(self):
        return f"Property({self.property!r}, {self.value!r})"


def node_class(name: str) -> type:
    cls = _CLASSES.get(name)
    if cls is None:
        cls = type(name, (AstNode,), {"__module__": "lightningcss"})
        _CLASSES[name] = cls
    return cls


def Node(kind: str, **fields) -> AstNode:
    """Build a typed AST node, for example ``Node("rgb", r=0, g=255, b=0, alpha=1)``."""
    fields = {"type": kind, **fields}
    return node_class(_class_name(kind))(**fields)


def _class_name(kind: str) -> str:
    if kind in _CLASS_NAMES:
        return _CLASS_NAMES[kind]
    return "".join(part[:1].upper() + part[1:] for part in kind.replace("_", "-").split("-") if part)


def _public_fields(obj) -> dict:
    return {key: value for key, value in vars(obj).items() if not key.startswith("_")}
