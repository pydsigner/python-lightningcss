"""
A python wrapper for the core CSS transformation functionality of lightningcss.
"""

from __future__ import annotations

from typing import Any, Callable, Iterable, Mapping, NewType, Sequence, Union

ParserFlags = NewType("ParserFlags", int)

VisitorNode = Any
VisitorResult = Any
VisitorCallback = Callable[[VisitorNode], VisitorResult]
NamedVisitorMap = Mapping[str, Union[VisitorCallback, Mapping[str, VisitorCallback]]]

VisitorDict = Mapping[str, Any]
VisitorLike = Union["Visitor", VisitorDict, Callable[["VisitorContext"], Union["Visitor", VisitorDict]]]


class AstNode:
    """Generic visitor AST node. Fields are attributes."""

    def __init__(self, **fields: Any) -> None: ...


class Scalar(AstNode):
    """A numeric CSS value with a unit, such as ``Scalar(12, "px")``."""

    value: float
    unit: str

    def __init__(self, value: float, unit: str) -> None: ...


class Raw(AstNode):
    """A raw CSS snippet parsed in place of a structured node."""

    css: str

    def __init__(self, css: str) -> None: ...


class Url(AstNode):
    url: str
    loc: Any

    def __init__(self, url: str, loc: Any = None) -> None: ...


class Property(AstNode):
    property: str
    value: Any

    def __init__(self, property: str, value: Any) -> None: ...


def Node(kind: str, **fields: Any) -> AstNode:
    """Build a typed AST node, for example ``Node("rgb", r=0, g=255, b=0, alpha=1)``."""


class Visitor:
    """
    Base class for visitors. Subclass this and override the visit methods for
    the node types you want to observe or mutate, then pass an instance to
    `process_stylesheet()` or `bundle_css()`. Visit types are inferred from the
    methods and named maps that are present.

    Callbacks receive Lightning CSS AST classes and lists. Lengths, angles,
    times, and resolutions are ``Scalar`` values. Returning `None` leaves the
    node unchanged. Returning a value of the same shape replaces the node.
    Rules, properties, tokens, selectors, and media queries may also return a
    list to replace one item with many; an empty list removes the item.
    Declarations and tokens may return ``Raw("...")``.
    """

    rules: NamedVisitorMap
    rules_exit: NamedVisitorMap
    properties: NamedVisitorMap
    properties_exit: NamedVisitorMap
    functions: NamedVisitorMap
    functions_exit: NamedVisitorMap
    tokens: NamedVisitorMap
    environment_variables: NamedVisitorMap
    environment_variables_exit: NamedVisitorMap

    def __init__(self) -> None: ...

    def visit_stylesheet(self, stylesheet: VisitorNode) -> VisitorResult: ...
    def visit_stylesheet_exit(self, stylesheet: VisitorNode) -> VisitorResult: ...
    def visit_rule(self, rule: VisitorNode) -> VisitorResult: ...
    def visit_rule_exit(self, rule: VisitorNode) -> VisitorResult: ...
    def visit_property(self, property: VisitorNode) -> VisitorResult: ...
    def visit_property_exit(self, property: VisitorNode) -> VisitorResult: ...
    def visit_url(self, url: VisitorNode) -> VisitorResult: ...
    def visit_color(self, color: VisitorNode) -> VisitorResult: ...
    def visit_image(self, image: VisitorNode) -> VisitorResult: ...
    def visit_image_exit(self, image: VisitorNode) -> VisitorResult: ...
    def visit_length(self, length: VisitorNode) -> VisitorResult: ...
    def visit_angle(self, angle: VisitorNode) -> VisitorResult: ...
    def visit_ratio(self, ratio: VisitorNode) -> VisitorResult: ...
    def visit_resolution(self, resolution: VisitorNode) -> VisitorResult: ...
    def visit_time(self, time: VisitorNode) -> VisitorResult: ...
    def visit_custom_ident(self, ident: VisitorNode) -> VisitorResult: ...
    def visit_dashed_ident(self, ident: VisitorNode) -> VisitorResult: ...
    def visit_media_query(self, query: VisitorNode) -> VisitorResult: ...
    def visit_media_query_exit(self, query: VisitorNode) -> VisitorResult: ...
    def visit_supports_condition(self, condition: VisitorNode) -> VisitorResult: ...
    def visit_supports_condition_exit(self, condition: VisitorNode) -> VisitorResult: ...
    def visit_selector(self, selector: VisitorNode) -> VisitorResult: ...
    def visit_token(self, token: VisitorNode) -> VisitorResult: ...
    def visit_function(self, function: VisitorNode) -> VisitorResult: ...
    def visit_function_exit(self, function: VisitorNode) -> VisitorResult: ...
    def visit_variable(self, variable: VisitorNode) -> VisitorResult: ...
    def visit_variable_exit(self, variable: VisitorNode) -> VisitorResult: ...
    def visit_environment_variable(self, variable: VisitorNode) -> VisitorResult: ...
    def visit_environment_variable_exit(self, variable: VisitorNode) -> VisitorResult: ...


class VisitorContext:
    """Context passed to callable visitors. Collects dependencies."""

    visitor: VisitorLike | None
    dependencies: list[dict[str, str]]

    def __init__(self, visitor: VisitorLike | None = None) -> None: ...
    def add_dependency(self, dependency: Mapping[str, str]) -> None: ...


CustomAtRuleConfig = Mapping[str, str]
CustomAtRules = Mapping[str, CustomAtRuleConfig]


def calc_parser_flags(
    nesting: bool = False,
    custom_media: bool = False,
    deep_selector_combinator: bool = False,
) -> ParserFlags:
    """
    Calculates the `parser_flags` argument of `process_stylesheet()` and `bundle_css()`.
    """


def compose_visitors(
    visitors: Sequence[VisitorLike],
) -> VisitorLike:
    """
    Combine multiple visitors into one. The stylesheet is visited in a single
    pass. If a visitor returns a new value, the other visitors may see it, but
    the original visitor does not revisit its own replacement.
    """


def process_stylesheet(
    code: str,
    /,
    filename: str = "",
    error_recovery: bool = False,
    parser_flags: ParserFlags = ParserFlags(0),
    unused_symbols: set[str] | None = None,
    browsers_list: list[str] | None = None,
    minify: bool = True,
    visitor: VisitorLike | None = None,
    custom_at_rules: CustomAtRules | None = None,
) -> str:
    """
    Processes the supplied CSS stylesheet and returns as a string.

    :param code: A string containing a CSS stylesheet.
    :param filename: Optional filename to be used in parser error messages.
    :param error_recovery: Whether or not to omit broken CSS rather than
        producing a parse error. Enable with caution!
    :param parser_flags: An optional flag created by `calc_parser_flags()`.
        See that function for more details.
    :param unused_symbols: An optional set of known unused symbols, like
        classnames, ids, or keyframe names, to be removed from the output.
        Note that symbols should be specified in bare form, i.e.
        `unused_symbols={'a', 'b'}`, not `unused_symbols={'.a', '#b'}`, and
        will remove both ids and classes if they share a name. Use with caution!
    :param browsers_list: An optional list of browserslist targets to be used
        to determine automatic prefixing and transpilation. If it is not
        specified, no prefixing/transpilation will occur.
    :param minify: If True, the final output will be minified. Otherwise, it
        will be pretty-printed.
    :param visitor: An optional visitor instance, callback dictionary, or
        callable that receives a `VisitorContext` and returns a visitor.
    :param custom_at_rules: Optional custom at-rule syntax definitions.
    :return: A string containing a processed CSS stylesheet.
    """


def bundle_css(
    path: str,
    /,
    error_recovery: bool = False,
    parser_flags: ParserFlags = ParserFlags(0),
    unused_symbols: set[str] | None = None,
    browsers_list: list[str] | None = None,
    minify: bool = True,
    visitor: VisitorLike | None = None,
    custom_at_rules: CustomAtRules | None = None,
) -> str:
    """
    Processes the supplied CSS stylesheet file and returns the bundle as a string.

    Resolves all `@import` rules to create a single CSS bundle. The resources
    referenced via `@import` are resolved relative to the main file.

    :param path: A string containing the path of the stylesheet file to process.
    :param error_recovery: Whether or not to omit broken CSS rather than
        producing a parse error. Enable with caution!
    :param parser_flags: An optional flag created by `calc_parser_flags()`.
        See that function for more details.
    :param unused_symbols: An optional set of known unused symbols, like
        classnames, ids, or keyframe names, to be removed from the output.
        Note that symbols should be specified in bare form, i.e.
        `unused_symbols={'a', 'b'}`, not `unused_symbols={'.a', '#b'}`, and
        will remove both ids and classes if they share a name. Use with caution!
    :param browsers_list: An optional list of browserslist targets to be used
        to determine automatic prefixing and transpilation. If it is not
        specified, no prefixing/transpilation will occur.
    :param minify: If True, the final output will be minified. Otherwise, it
        will be pretty-printed.
    :param visitor: An optional visitor instance, callback dictionary, or
        callable that receives a `VisitorContext` and returns a visitor.
    :param custom_at_rules: Optional custom at-rule syntax definitions.
    :return: A string containing the CSS bundle.
    """
