import lightningcss as lcss
import pytest


def test_minify():
    code = ".content { margin-inline: 3vw; padding: 1rem 2rem 1rem 2rem; }"
    expected = ".content{margin-inline:3vw;padding:1rem 2rem}"

    result = lcss.process_stylesheet(code)
    assert result == expected

def test_pretty_print():
    code = ".content { margin: 3vw; }"
    expected = ".content {\n  margin: 3vw;\n}\n"

    result = lcss.process_stylesheet(code, minify=False)
    assert result == expected

def test_parse_error():
    code = "img { display: block; } nonsense }{ non-terminated"

    with pytest.raises(ValueError):
        lcss.process_stylesheet(code)

def test_error_recovery():
    code = "img { display: block; } nonsense }{ non-terminated"
    expected = "img{display:block}"

    with pytest.raises(ValueError):
        lcss.process_stylesheet(code, error_recovery=False)

    result = lcss.process_stylesheet(code, error_recovery=True)
    assert result == expected


def test_visitor_method_dispatch_multiple_mutations():
    code = ".content{background-image:url('a.png');margin-top:10px;color:red}"

    class MutatingVisitor(lcss.Visitor):
        def visit_url(self, value):
            return {"url": "b.png"}

        def visit_length(self, value):
            return {"unit": value["unit"], "value": value["value"] + 5}

        def visit_color(self, value):
            return {"type": "rgb", "r": 0, "g": 255, "b": 0, "alpha": 1}

    result = lcss.process_stylesheet(code, visitor=MutatingVisitor())

    assert "url(b.png)" in result
    assert "margin-top:15px" in result
    assert "#0f0" in result


def test_visitor_rule_observation_dispatch():
    code = ".content{color:red}"
    seen_rules = []

    class ObservingVisitor(lcss.Visitor):
        def visit_rule(self, value):
            seen_rules.append(value)
            return None

    result = lcss.process_stylesheet(code, visitor=ObservingVisitor())

    assert result == ".content{color:red}"
    assert len(seen_rules) == 1
    assert seen_rules[0]["type"] == "style"
