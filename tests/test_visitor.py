import lightningcss as lcss


def test_length_visitor_doubles_px():
    result = lcss.process_stylesheet(
        ".foo { width: 12px; }",
        visitor={
            "Length": lambda length: {
                "unit": length["unit"],
                "value": length["value"] * 2,
            }
        },
    )
    assert result == ".foo{width:24px}"


def test_property_overflow_inserts_webkit_scrolling():
    def overflow(property):
        return [
            {
                "property": "custom",
                "value": {
                    "name": "-webkit-overflow-scrolling",
                    "value": [
                        {
                            "type": "token",
                            "value": {"type": "ident", "value": "touch"},
                        }
                    ],
                },
            },
            property,
        ]

    result = lcss.process_stylesheet(
        ".foo { overflow: auto; }",
        visitor={"Property": {"overflow": overflow}},
    )
    assert result == ".foo{-webkit-overflow-scrolling:touch;overflow:auto}"


def test_custom_size_property_expands():
    def size(property):
        if property["value"][0]["type"] == "length":
            value = {
                "type": "length-percentage",
                "value": {
                    "type": "dimension",
                    "value": property["value"][0]["value"],
                },
            }
            return [
                {"property": "width", "value": value},
                {"property": "height", "value": value},
            ]

    result = lcss.process_stylesheet(
        ".foo { size: 12px; }",
        visitor={"properties": {"custom": {"size": size}}},
    )
    assert result == ".foo{width:12px;height:12px}"


def test_function_raw_color():
    result = lcss.process_stylesheet(
        ".foo { color: color('red'); }",
        visitor={"Function": {"color": lambda _fn: {"raw": "rgb(255, 0, 0)"}}},
    )
    assert result == ".foo{color:red}"


def test_function_exit_and_environment_variable():
    def double(function):
        if function["arguments"][0]["type"] == "length":
            return {
                "type": "length",
                "value": {
                    "unit": function["arguments"][0]["value"]["unit"],
                    "value": function["arguments"][0]["value"]["value"] * 2,
                },
            }

    result = lcss.process_stylesheet(
        ".foo { padding: double(env(--branding-padding)); }",
        visitor={
            "FunctionExit": {"double": double},
            "EnvironmentVariable": {
                "--branding-padding": lambda _env: {
                    "type": "length",
                    "value": {"unit": "px", "value": 20},
                }
            },
        },
    )
    assert result == ".foo{padding:40px}"


def test_unknown_at_rule_and_token_replacement():
    declared = {}

    def unknown(rule):
        declared[rule["name"]] = rule["prelude"]
        return []

    def at_keyword(token):
        return declared.get(token["value"])

    result = lcss.process_stylesheet(
        """
        @blue #056ef0;

        .menu_link {
          background: @blue;
        }
        """,
        visitor={
            "Rule": {"unknown": unknown},
            "Token": {"at-keyword": at_keyword},
        },
    )
    assert result == ".menu_link{background:#056ef0}"


def test_custom_at_rules_mixin_apply():
    mixins = {}

    def mixin(rule):
        mixins[rule["prelude"]["value"]] = rule["body"]["value"]
        return []

    def apply(rule):
        return mixins.get(rule["prelude"]["value"])

    result = lcss.process_stylesheet(
        """
        @mixin color {
          color: red;

          &.bar {
            color: yellow;
          }
        }

        .foo {
          @apply color;
        }
        """,
        parser_flags=lcss.calc_parser_flags(nesting=True),
        browsers_list=["chrome >= 100"],
        custom_at_rules={
            "mixin": {"prelude": "<custom-ident>", "body": "style-block"},
            "apply": {"prelude": "<custom-ident>"},
        },
        visitor={"rules": {"custom": {"mixin": mixin, "apply": apply}}},
    )
    assert result == ".foo{color:red}.foo.bar{color:#ff0}"


def test_callable_visitor_add_dependency():
    captured = {}

    def visitor(ctx):
        captured["ctx"] = ctx

        def dep(rule):
            file = next(
                token["value"]["value"]
                for token in rule["prelude"]
                if token.get("type") == "token" and token["value"]["type"] == "string"
            )
            ctx.add_dependency({"type": "file", "filePath": file})
            return []

        def glob(rule):
            glob_value = next(
                token["value"]["value"]
                for token in rule["prelude"]
                if token.get("type") == "token" and token["value"]["type"] == "string"
            )
            ctx.add_dependency({"type": "glob", "glob": glob_value})
            return []

        return {"rules": {"unknown": {"dep": dep, "glob": glob}}}

    result = lcss.process_stylesheet(
        """
        @dep "foo.js";
        @glob "**/*.json";

        .foo {
          width: 32px;
        }
        """,
        visitor=visitor,
    )
    assert result == ".foo{width:32px}"
    assert captured["ctx"].dependencies == [
        {"type": "file", "file_path": "foo.js"},
        {"type": "glob", "glob": "**/*.json"},
    ]


def test_compose_visitors_env_and_double():
    environment_visitor = {
        "EnvironmentVariable": {
            "--branding-padding": lambda _env: {
                "type": "length",
                "value": {"unit": "px", "value": 20},
            }
        }
    }

    def double(function):
        if function["arguments"][0]["type"] == "length":
            return {
                "type": "length",
                "value": {
                    "unit": function["arguments"][0]["value"]["unit"],
                    "value": function["arguments"][0]["value"]["value"] * 2,
                },
            }

    result = lcss.process_stylesheet(
        ".foo { padding: double(env(--branding-padding)); }",
        visitor=lcss.compose_visitors(
            [environment_visitor, {"FunctionExit": {"double": double}}]
        ),
    )
    assert result == ".foo{padding:40px}"


def test_returning_none_leaves_css_unchanged():
    result = lcss.process_stylesheet(
        ".foo { width: 12px; }",
        visitor={"visit_length": lambda _length: None},
    )
    assert result == ".foo{width:12px}"


def test_returning_empty_list_removes_rule_and_property():
    result = lcss.process_stylesheet(
        ".foo { color: red; width: 12px; } .bar { color: blue; }",
        visitor={
            "visit_rule": lambda rule: [] if rule["type"] == "style" and _is_bar(rule) else None,
            "visit_property": lambda prop: [] if prop.get("property") == "width" else None,
        },
    )
    assert result == ".foo{color:red}"


def _is_bar(rule):
    selectors = rule.get("value", {}).get("selectors", [])
    return any(".bar" in str(selector) or selector == [["class", "bar"]] or _selector_has_class(selector, "bar") for selector in selectors)


def _selector_has_class(selector, name):
    if isinstance(selector, list):
        return any(
            isinstance(component, dict)
            and component.get("type") == "class"
            and component.get("name") == name
            for component in selector
        )
    return False


def test_visitor_exception_surfaces():
    def boom(_length):
        raise RuntimeError("visitor failed")

    try:
        lcss.process_stylesheet(".foo { width: 12px; }", visitor={"visit_length": boom})
    except RuntimeError as exc:
        assert "visitor failed" in str(exc)
    else:
        raise AssertionError("expected visitor exception")


def test_visitor_class_snake_case_methods():
    class DoubleLengths(lcss.Visitor):
        def visit_length(self, length):
            return {"unit": length["unit"], "value": length["value"] * 2}

    result = lcss.process_stylesheet(".foo { width: 12px; }", visitor=DoubleLengths())
    assert result == ".foo{width:24px}"


def test_selector_identity_and_rename():
    result = lcss.process_stylesheet(
        ".foo { color: red; }",
        visitor={"Selector": lambda selector: selector},
    )
    assert result == ".foo{color:red}"

    def rename(selector):
        renamed = []
        for component in selector:
            component = dict(component)
            if component.get("type") == "class" and component.get("name") == "foo":
                component["name"] = "bar"
            renamed.append(component)
        return renamed

    result = lcss.process_stylesheet(".foo { color: red; }", visitor={"Selector": rename})
    assert result == ".bar{color:red}"


def test_selector_list_replacement_and_removal():
    def split_selector(selector):
        if selector == [{"type": "class", "name": "foo"}]:
            return [
                [{"type": "class", "name": "foo"}],
                [{"type": "class", "name": "bar"}],
            ]
        return None

    result = lcss.process_stylesheet(
        ".foo { color: red; } .baz { color: blue; }",
        visitor={"Selector": split_selector},
    )
    assert result == ".foo,.bar{color:red}.baz{color:#00f}"

    result = lcss.process_stylesheet(
        ".foo { color: red; } .bar { color: blue; }",
        visitor={
            "Selector": lambda selector: []
            if selector == [{"type": "class", "name": "foo"}]
            else None
        },
    )
    assert result == ".bar{color:#00f}"
