# /// script
# requires-python = ">=3.12"
# dependencies = ["fonttools>=4.60"]
# ///
"""Generates src/icons/table.rs: how Nerd Font icons are scaled and aligned in their cells,
and testdata/fonts/KukkaTestSymbols.ttf, a few icons for the tests.

The rules are the Nerd Fonts patcher's (font-patcher's patch sets, attributes and scale
groups), extracted the way Ghostty's src/font/nerd_font_codegen.py does (MIT, Copyright (c)
2024 Mitchell Hashimoto, Ghostty contributors), so icons look the same as in a patched font
and in Ghostty. Scale groups need glyph bounds, read from the Symbols Nerd Font; codepoints
of the original symbol fonts map to Nerd Font codepoints through those fonts' cmaps.

    uv run crates/kukka-text/scripts/nerd_fonts.py [DOWNLOAD_DIR]

Downloads (font-patcher, Symbols Nerd Font, original symbol fonts) go to DOWNLOAD_DIR,
default target/nerd-fonts. font-patcher is parsed, never executed.
"""

import ast
import io
import math
import sys
import urllib.request
import zipfile
from pathlib import Path

from fontTools import subset
from fontTools.pens.boundsPen import BoundsPen
from fontTools.ttLib import TTFont, TTLibError

VERSION = "3.5.1"
TAG_URL = f"https://raw.githubusercontent.com/ryanoasis/nerd-fonts/v{VERSION}"
SYMBOLS_ZIP = f"https://github.com/ryanoasis/nerd-fonts/releases/download/v{VERSION}/NerdFontsSymbolsOnly.zip"
ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / "crates/kukka-text/src/icons/table.rs"
TEST_FONT = ROOT / "crates/kukka-text/testdata/fonts/KukkaTestSymbols.ttf"
# From MIT-licensed sets only: Powerline, Powerline Extra, Octicons, Nerd Fonts' own, Devicons.
TEST_GLYPHS = [0x2630, 0xE0A0, 0xE0B4, 0xE0B6, 0xE0C0, 0xE5FF, 0xE712, 0xF413, 0xF418]
TEST_FONT_NOTE = f"""KukkaTestSymbols.ttf is a subset of Symbols Nerd Font {VERSION}
(https://github.com/ryanoasis/nerd-fonts), renamed so that an installed Nerd Font never
stands in for it, made by crates/kukka-text/scripts/nerd_fonts.py. Its glyphs come from
Powerline Symbols, Powerline Extra Symbols, Octicons, Devicons and Nerd Fonts' own icons,
all under the MIT License:

"""

# font-patcher's command line as Ghostty evaluates it: every icon set, nothing custom.
ARGS = {
    "careful": False,
    "custom": False,
    "fontawesome": True,
    "fontawesomeextension": True,
    "fontlogos": True,
    "octicons": True,
    "codicons": True,
    "powersymbols": True,
    "pomicons": True,
    "powerline": True,
    "powerlineextra": True,
    "material": True,
    "weather": True,
}
# Flags computed in statements the extractor does not follow. Box drawing and Braille are
# drawn as sprites by kukka (and only patched into monospaced fonts anyway).
FLAGS = {"basics_enabled": True, "box_enabled": False, "box_keep": False, "braille_enabled": False}


def fetch(url: str, path: Path) -> Path:
    if not path.exists():
        print(f"downloading {url}")
        path.parent.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen(url) as response:
            path.write_bytes(response.read())
    return path


class Evaluator:
    """Evaluates the literal-ish expressions of font-patcher's setup_patch_set without eval."""

    def __init__(self, symbols: dict[str, ast.expr]):
        self.symbols = symbols

    def eval(self, node: ast.expr):
        match node:
            case ast.Constant(value=value):
                return value
            case ast.Name(id=name) if name in FLAGS:
                return FLAGS[name]
            case ast.Name(id=name) if name in self.symbols:
                return self.eval(self.symbols[name])
            case ast.Attribute(value=ast.Attribute(value=ast.Name(id="self"), attr="args"), attr=attr):
                return ARGS.get(attr, False)
            case ast.Attribute(value=ast.Name(id="self")):
                return None  # methods such as get_braille_font, only used by disabled sets
            case ast.BoolOp(op=ast.And(), values=values):
                return all(self.eval(v) for v in values)
            case ast.BoolOp(op=ast.Or(), values=values):
                return any(self.eval(v) for v in values)
            case ast.UnaryOp(op=ast.Not(), operand=operand):
                return not self.eval(operand)
            case ast.UnaryOp(op=ast.USub(), operand=operand):
                return -self.eval(operand)
            case ast.BinOp(left=left, op=ast.Add(), right=right):
                return self.eval(left) + self.eval(right)
            case ast.BinOp(left=left, op=ast.Sub(), right=right):
                return self.eval(left) - self.eval(right)
            case ast.Call(func=ast.Name(id="range"), args=args):
                return range(*(self.eval(a) for a in args))
            case ast.List(elts=elts) | ast.Tuple(elts=elts):
                out = []
                for elt in elts:
                    if isinstance(elt, ast.Starred):
                        out.extend(self.eval(elt.value))
                    else:
                        out.append(self.eval(elt))
                return out
            case ast.Dict(keys=keys, values=values):
                return {self.eval(k): self.eval(v) for k, v in zip(keys, values)}
        raise ValueError(f"unsupported expression: {ast.unparse(node)}")


def patch_sets(source: str) -> list[dict]:
    tree = ast.parse(source)
    version = next(
        ast.literal_eval(n.value)
        for n in tree.body
        if isinstance(n, ast.Assign) and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "version"
    )
    assert version == VERSION, f"font-patcher is {version}, expected {VERSION}"
    patcher = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "font_patcher")
    setup = next(n for n in patcher.body if isinstance(n, ast.FunctionDef) and n.name == "setup_patch_set")
    symbols = {
        stmt.targets[0].id: stmt.value
        for stmt in setup.body
        if isinstance(stmt, ast.Assign) and len(stmt.targets) == 1 and isinstance(stmt.targets[0], ast.Name)
    }
    evaluator = Evaluator(symbols)
    sets = []
    for stmt in setup.body:
        if not (isinstance(stmt, ast.Assign) and isinstance(stmt.targets[0], ast.Attribute)):
            continue
        if stmt.targets[0].attr != "patch_set":
            continue
        for elt in stmt.value.elts:
            entry = {}
            for key, value in zip(elt.keys, elt.values):
                entry[ast.literal_eval(key)] = value
            if not evaluator.eval(entry["Enabled"]):
                continue
            sets.append({k: evaluator.eval(v) for k, v in entry.items() if k not in ("Enabled", "Font")})
    return sets


def codepoint_tables(sets: list[dict], nerd_cmap: dict[int, str], glyph_dir: Path) -> dict[str, dict[int, int]]:
    """Original codepoint -> Nerd Font codepoint, per patch set name."""
    tables: dict[str, dict[int, int]] = {}
    used: set[int] = set()
    for entry in sets:
        name = entry["Name"]
        source = fetch(f"{TAG_URL}/src/glyphs/{entry['Filename']}", glyph_dir / entry["Filename"])
        try:
            with TTFont(source) as font:
                cmap = font.getBestCmap()
        except TTLibError:
            cmap = None  # FontForge sources; fine for exact sets
        if entry["Exact"]:
            assert entry["SrcStart"] is None
            target = 0
        else:
            assert entry["SrcStart"] and cmap is not None
            target = entry["SrcStart"] - 1
        table = tables.setdefault(name, {})
        for original in range(entry["SymStart"], entry["SymEnd"] + 1):
            if cmap is not None and original not in cmap:
                continue
            target = target + 1 if not entry["Exact"] else original
            if target not in nerd_cmap:
                raise ValueError(f"{target:#x} of {name} missing from the Symbols Nerd Font")
            if target in used:
                raise ValueError(f"{target:#x} of {name} assigned twice")
            table[original] = target
            used.add(target)
    return tables


def entries(sets: list[dict], font: TTFont, glyph_dir: Path) -> dict[int, dict]:
    cmap = font.getBestCmap()
    glyphs = font.getGlyphSet()
    tables = codepoint_tables(sets, cmap, glyph_dir)

    def bounds(cp: int):
        pen = BoundsPen(glyphSet=glyphs)
        glyphs[cmap[cp]].draw(pen)
        return pen.bounds

    out: dict[int, dict] = {}
    for entry in sets:
        name, attributes, table = entry["Name"], entry["Attributes"], tables[entry["Name"]]
        found: dict[int, dict] = {}
        for original in range(entry["SymStart"], entry["SymEnd"] + 1):
            if original not in table:
                continue
            target = table[original]
            if target in out:
                raise ValueError(f"{target:#x} of {name} assigned twice")
            found[target] = dict(attributes.get(original, attributes["default"]))
        rules = entry["ScaleRules"]
        for group in (rules or {}).get("ScaleGroups", []):
            x0 = y0 = math.inf
            x1 = y1 = -math.inf
            individual: dict[int, tuple] = {}
            advances: set[float] = set()
            for original in group:
                if original not in table:
                    # Progress Indicators list 0xEDFF only to pad their group vertically like a
                    # stretched powerline glyph; any such glyph has the same vertical bounds.
                    if name == "Progress Indicators" and original == 0xEDFF:
                        b = bounds(0xE0B0)
                        y0, y1 = min(b[1], y0), max(b[3], y1)
                    continue
                target = table[original]
                advances.add(glyphs[cmap[target]].width)
                b = bounds(target)
                individual[target] = b
                x0, y0, x1, y1 = min(b[0], x0), min(b[1], y0), max(b[2], x1), max(b[3], y1)
            width, height = x1 - x0, y1 - y0
            monospace = len(individual) > 1 and len(advances) == 1
            for original in group:
                target = table.get(original)
                # Glyphs keep the first group they appear in; groups may cross patch sets.
                if target not in found or "relative_height" in found[target]:
                    continue
                b = individual[target]
                found[target]["relative_height"] = (b[3] - b[1]) / height
                found[target]["relative_y"] = (b[1] - y0) / height
                if monospace:
                    found[target]["relative_width"] = (b[2] - b[0]) / width
                    found[target]["relative_x"] = (b[0] - x0) / width
        out |= found
    return out


ALIGN = {"l": "Start", "r": "End", "c": "Center1"}


def constraint(attr: dict) -> str:
    """The Rust `Constraint` literal for one glyph (mapping as in Ghostty's codegen)."""
    stretch = attr.get("stretch", "")
    params = attr.get("params", {})
    if "pa" in stretch:
        size = "Cover" if "!" in stretch or params.get("overlap") else "FitCover1"
    elif "xy" in stretch:
        size = "Stretch"
    else:
        raise ValueError(f"unknown stretch rule {stretch!r}")
    # `^`: scale to the full cell height, not the icon height.
    height = "Cell" if "^" in stretch else "Icon"
    max_width = 1 if "1" in stretch or ("pa" not in stretch and "2" not in stretch) else 2
    overlap = params.get("overlap", 0.0)
    y_padding = params.get("ypadding", 0.0)
    if overlap:
        # font-patcher caps vertical overlap at 0.01.
        v = -min(0.01, overlap) / 2
        pad = [v, -overlap / 2, -overlap / 2, v]
    elif y_padding:
        pad = [y_padding / 2, 0.0, 0.0, y_padding / 2]
    else:
        pad = [0.0, 0.0, 0.0, 0.0]
    relative = [attr.get(k, d) for k, d in (("relative_width", 1.0), ("relative_height", 1.0), ("relative_x", 0.0), ("relative_y", 0.0))]
    ratio = params.get("xy-ratio", -1.0)
    floats = lambda values: ", ".join(f"{float(v)!r}" for v in values)
    return (
        f"C {{ size: {size}, height: {height}, max_width: {max_width}, "
        f"align_h: {ALIGN.get(attr.get('align', ''), 'Keep')}, align_v: {ALIGN.get(attr.get('valign', ''), 'Keep')}, "
        f"pad: [{floats(pad)}], relative: [{floats(relative)}], "
        f"max_xy_ratio: {f'Some({float(ratio)!r})' if ratio > 0 else 'None'} }}"
    )


def write_test_font(data: bytes, license_text: str) -> None:
    font = TTFont(io.BytesIO(data), recalcTimestamp=False)
    options = subset.Options()
    options.hinting = False
    options.layout_features = []
    options.name_IDs = ["*"]
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=TEST_GLYPHS)
    subsetter.subset(font)
    names = {1: "Kukka Test Symbols", 3: f"Kukka Test Symbols {VERSION}", 4: "Kukka Test Symbols", 6: "KukkaTestSymbols-Regular", 16: "Kukka Test Symbols"}
    for record in font["name"].names:
        if record.nameID in names:
            record.string = names[record.nameID]
    font.save(TEST_FONT)
    TEST_FONT.with_name("KukkaTestSymbols-LICENSE.txt").write_text(TEST_FONT_NOTE + license_text, encoding="utf-8")
    print(f"wrote {TEST_FONT}: {len(TEST_GLYPHS)} glyphs")


def main() -> None:
    downloads = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "target/nerd-fonts"
    work = downloads / VERSION
    patcher = fetch(f"{TAG_URL}/font-patcher", work / "font-patcher")
    zip_path = fetch(SYMBOLS_ZIP, work / "NerdFontsSymbolsOnly.zip")
    with zipfile.ZipFile(zip_path) as z:
        data = z.read("SymbolsNerdFont-Regular.ttf")
        write_test_font(data, z.read("LICENSE").decode("utf-8"))
    font = TTFont(io.BytesIO(data))

    sets = patch_sets(patcher.read_text(encoding="utf-8"))
    literals = {cp: constraint(attr) for cp, attr in entries(sets, font, work / "glyphs").items()}

    distinct = sorted(set(literals.values()))
    index = {literal: i for i, literal in enumerate(distinct)}
    ranges: list[list[int]] = []
    for cp in sorted(literals):
        i = index[literals[cp]]
        if ranges and ranges[-1][1] == cp - 1 and ranges[-1][2] == i:
            ranges[-1][1] = cp
        else:
            ranges.append([cp, cp, i])

    lines = [
        f"//! Generated by `scripts/nerd_fonts.py` from Nerd Fonts {VERSION}. Do not edit.",
        "",
        "use super::Align::*;",
        "use super::Constraint as C;",
        "use super::Height::*;",
        "use super::Size::*;",
        "",
        f"pub(super) static CONSTRAINTS: [C; {len(distinct)}] = [",
        *(f"    {literal}," for literal in distinct),
        "];",
        "",
        "/// First and last codepoint and the index into `CONSTRAINTS`, sorted.",
        f"pub(super) static RANGES: [(u32, u32, u16); {len(ranges)}] = [",
        *(f"    (0x{a:X}, 0x{b:X}, {i})," for a, b, i in ranges),
        "];",
        "",
    ]
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print(f"wrote {OUT}: {len(literals)} codepoints, {len(ranges)} ranges, {len(distinct)} constraints")


if __name__ == "__main__":
    main()
