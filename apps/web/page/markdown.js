// The Markdown of an agent as elements. All text goes through text nodes and each address through
// `address`: nothing that an agent writes becomes HTML.

import { el } from "./dom.js";

const FENCE = /^ {0,12}(`{3,}|~{3,})\s*([^`]*)$/;
const HEADING = /^ {0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const RULE = /^ {0,3}([-*_])(\s*\1){2,}\s*$/;
const ITEM = /^(\s*)([-*+•]|\d{1,9}[.)])(\s+)(.*)$/;
const QUOTE = /^ {0,3}>\s?(.*)$/;
const TABLE_LINE = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;

const width = (text) => /^\s*/.exec(text)[0].replaceAll("\t", "    ").length;

/** The elements of `text`. `act` has `link(url)`, which gives an address or null, `path(path,
 * event)` and `copy(text)`. */
export function markdown(text, act) {
  return blocks(text.replaceAll("\r", "").split("\n"), act, 0);
}

function blocks(lines, act, depth) {
  const out = [];
  let words = [];
  const paragraph = () => {
    if (words.length) out.push(el("p", {}, inline(joined(words), act)));
    words = [];
  };
  for (let at = 0; at < lines.length; at += 1) {
    const line = lines[at];
    if (!line.trim()) { paragraph(); continue; }
    const fence = FENCE.exec(line);
    if (fence) {
      paragraph();
      const code = [];
      const indent = width(line);
      for (at += 1; at < lines.length; at += 1) {
        const end = FENCE.exec(lines[at]);
        if (end && !end[2] && end[1][0] === fence[1][0] && end[1].length >= fence[1].length) break;
        code.push(lines[at].slice(Math.min(indent, width(lines[at]))));
      }
      out.push(codeBlock(code.join("\n"), fence[2].trim().split(/\s/)[0], act));
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      paragraph();
      out.push(el(`h${Math.min(6, heading[1].length + 1)}`, {}, inline(heading[2], act)));
      continue;
    }
    if (RULE.test(line)) { paragraph(); out.push(el("hr")); continue; }
    if (line.includes("|") && TABLE_LINE.test(lines[at + 1] ?? "") && lines[at + 1].includes("-")
      && cells(line).length === cells(lines[at + 1]).length && cells(line).length > 1) {
      paragraph();
      const rows = [];
      let next = at + 2;
      for (; next < lines.length && lines[next].includes("|"); next += 1) rows.push(cells(lines[next]));
      out.push(table(cells(line), cells(lines[at + 1]), rows, act));
      at = next - 1;
      continue;
    }
    if (depth < 8) {
      if (QUOTE.test(line)) {
        paragraph();
        const inside = [];
        for (; at < lines.length && QUOTE.test(lines[at]); at += 1) inside.push(QUOTE.exec(lines[at])[1]);
        at -= 1;
        out.push(el("blockquote", {}, blocks(inside, act, depth + 1)));
        continue;
      }
      const item = ITEM.exec(line);
      // In the middle of a paragraph only a list that starts at 1 is one: not "in\n2025. So".
      if (item && (!words.length || !/^\d/.test(item[2]) || /^1[.)]/.test(item[2]))) {
        paragraph();
        const [list, next] = listAt(lines, at, act, depth);
        out.push(list);
        at = next - 1;
        continue;
      }
    }
    words.push(line.trim());
  }
  paragraph();
  return out;
}

function listAt(lines, start, act, depth) {
  const first = ITEM.exec(lines[start]);
  const left = width(lines[start]);
  const ordered = /^\d/.test(first[2]);
  const list = el(ordered ? "ol" : "ul", ordered && parseInt(first[2], 10) !== 1 ? { start: parseInt(first[2], 10) } : {});
  let at = start;
  while (at < lines.length) {
    const item = ITEM.exec(lines[at]);
    if (!item || Math.abs(width(lines[at]) - left) > 1 || /^\d/.test(item[2]) !== ordered || RULE.test(lines[at])) break;
    const inside = left + item[2].length + 1;
    const own = [item[4]];
    for (at += 1; at < lines.length; at += 1) {
      const line = lines[at];
      if (!line.trim()) {
        // An empty line ends the item when what comes next is not in it.
        const next = lines.slice(at + 1).find((each) => each.trim());
        if (!next || width(next) <= left + (ITEM.test(next) ? 1 : 0)) break;
        own.push("");
        continue;
      }
      if (width(line) <= left + 1 && (ITEM.test(line) || HEADING.test(line) || FENCE.test(line) || RULE.test(line))) break;
      own.push(line.slice(Math.min(inside, width(line))));
    }
    const task = /^\[([ xX])\]\s+/.exec(own[0]);
    if (task) own[0] = own[0].slice(task[0].length);
    const content = blocks(own, act, depth + 1);
    // The text of a short item is not a paragraph of its own.
    const parts = content[0]?.tagName === "P" ? [...content[0].childNodes, ...content.slice(1)] : content;
    list.append(el(task ? "li.task" : "li", {}, task ? el(`span.box${task[1] === " " ? "" : ".done"}`, {}, task[1] === " " ? "" : "✓") : null, parts));
    const gap = at;
    while (at < lines.length && !lines[at].trim()) at += 1;
    const next = at < lines.length && ITEM.exec(lines[at]);
    if (!next || Math.abs(width(lines[at]) - left) > 1 || /^\d/.test(next[2]) !== ordered) { at = gap; break; }
  }
  return [list, Math.max(at, start + 1)];
}

function cells(line) {
  const out = [""];
  let code = false;
  const text = line.trim().replace(/^\|/, "");
  for (let i = 0; i < text.length; i += 1) {
    if (text[i] === "\\" && text[i + 1] === "|") { out[out.length - 1] += "|"; i += 1; continue; }
    if (text[i] === "`") code = !code && text.indexOf("`", i + 1) > 0;
    if (text[i] === "|" && !code) out.push(""); else out[out.length - 1] += text[i];
  }
  if (/\|$/.test(text)) out.pop();
  return out.map((cell) => cell.trim());
}

function table(head, lines, rows, act) {
  const sides = lines.map((line) => (/^:.*:$/.test(line) ? "center" : /:$/.test(line) ? "right" : ""));
  const row = (tag, texts) => el("tr", {}, head.map((_, i) => {
    const cell = el(tag, {}, inline(texts[i] ?? "", act));
    if (sides[i]) cell.style.textAlign = sides[i];
    return cell;
  }));
  return el("div.pans.table", {}, el("table", {}, el("thead", {}, row("th", head)), el("tbody", {}, rows.map((each) => row("td", each)))));
}

export function codeBlock(text, language, act) {
  const button = el("button.copy", { ariaLabel: "Copy the Code", onclick: () => {
    act.copy(text);
    button.textContent = "Copied";
    setTimeout(() => { button.textContent = "Copy"; }, 1500);
  } }, "Copy");
  return el("div.code", {}, el("div.about", {}, el("span", {}, language || "text"), button), el("pre.pans", {}, el("code", {}, text)));
}

// In the order of the places in the text; the first that fits wins.
const INLINE = new RegExp([
  "(?<code>(?<ticks>`+)(?<codeText>[^]*?[^`])\\k<ticks>(?!`))",
  "(?<escape>\\\\[\\\\`*_{}\\[\\]()#+.!|<>~-])",
  "(?<image>!?)\\[(?<label>(?:[^\\[\\]\\n]|\\[[^\\]\\n]*\\]){1,500})\\]\\((?:<(?<angle>[^>\\n]+)>|(?<target>(?:[^\\s()]|\\([^\\s()]*\\))+))(?:\\s+\"[^\"\\n]*\")?\\)",
  "<(?<auto>https?:[^\\s<>]+)>",
  "(?<strong>\\*\\*(?=\\S)(?<strongText>[^]{1,2000}?\\S)\\*\\*|\\b__(?=\\S)(?<strongLow>[^_\\n]+)__\\b)",
  "(?<strike>~~(?=\\S)(?<strikeText>[^~\\n]+)~~)",
  "(?<soft>(?<!\\w)\\*(?=[^\\s*])(?<softText>[^*\\n]*[^\\s*])\\*(?!\\*)|(?<![\\w/.-])_(?=[^\\s_])(?<softLow>[^_\\n]*[^\\s_])_(?![\\w/]))",
  "(?<bare>https?:\\/\\/[^\\s<>\"'`|]+)",
  "(?<path>(?<![\\w/.:~@-])(?:~|\\.{1,2})?\\/(?:[\\w.@+-]+\\/)*[\\w.@+-]*\\w(?::\\d+(?:[:-]\\d+)?)?|(?<![\\w/.:~@-])(?:[\\w.@+-]+\\/){1,}[\\w@+-][\\w.@+-]*\\.[A-Za-z]\\w{0,7}(?::\\d+(?:[:-]\\d+)?)?(?!\\w))",
].join("|"), "gu");

/** One with a slash in it, and nothing that a command has. */
const PATH = /^(?:file:\/\/)?((?:~|\.{1,2})?\/[^\s'"`$|;&<>*?]+|(?:[\w.@+-]+\/)+[\w.@+-]+)$/;
const isPath = (text) => PATH.test(text) && /\w/.test(text) && text.length > 3 && !/^\/\w+$/.test(text);

function inline(text, act, depth = 0) {
  const out = [];
  let from = 0;
  // Text of this length in one paragraph is data, and slow to look through.
  if (depth > 6 || text.length > 20000) return [text];
  for (const match of text.matchAll(INLINE)) {
    if (match.index < from) continue;
    const is = match.groups;
    let end = match.index + match[0].length;
    let made;
    if (is.code) {
      const code = is.codeText.replaceAll("\n", " ").replace(/^ (.*\S.*) $/, "$1");
      made = isPath(code) ? path(code, act) : link(code, [el("code", {}, code)], act, /^https?:/.test(code)) ?? el("code", {}, code);
    } else if (is.escape) made = is.escape[1];
    else if (is.label) {
      const target = is.angle ?? is.target;
      const inside = inline(is.label, act, depth + 1);
      made = link(target, inside, act, true)
        ?? (/^[\w+.-]+:/.test(target) && !target.startsWith("file:") ? el("span", {}, inside) : path(target, act, is.label));
    } else if (is.auto) made = link(is.auto, [shortUrl(is.auto)], act, true) ?? is.auto;
    else if (is.strong) made = el("strong", {}, inline(is.strongText ?? is.strongLow, act, depth + 1));
    else if (is.strike) made = el("s", {}, inline(is.strikeText, act, depth + 1));
    else if (is.soft) made = el("em", {}, inline(is.softText ?? is.softLow, act, depth + 1));
    else if (is.bare) {
      // The end of a sentence is not a part of the address.
      let url = is.bare.replace(/[.,;:!?*_~]+$/, "");
      while (/[)\]]$/.test(url) && (url.match(/[([]/g)?.length ?? 0) < url.match(/[)\]]/g).length) url = url.slice(0, -1).replace(/[.,;:!?]+$/, "");
      end = match.index + url.length;
      made = link(url, [shortUrl(url)], act, true) ?? url;
    } else {
      if (!isPath(is.path.replace(/:\d[\d:-]*$/, ""))) continue;
      made = path(is.path, act);
    }
    if (match.index > from) out.push(text.slice(from, match.index));
    out.push(made);
    from = end;
  }
  if (from < text.length) out.push(text.slice(from));
  return out.flatMap(breaks);
}

/** A new line of an agent is meant as one, but not after a long line: there it only wraps. */
const breaks = (part) => (typeof part === "string" && part.includes("\v")
  ? part.split("\v").flatMap((line, i) => (i ? [el("br"), line] : [line])) : [part]);
const joined = (lines) => lines.reduce((text, line, i) => text + (lines[i - 1].length > 60 ? "\n" : "\v") + line);

function link(url, content, act, wanted) {
  if (!wanted || !/^https?:\/\//i.test(url)) return null;
  const href = act.link(url);
  return href ? el("a", { href, target: "_blank", rel: "noopener noreferrer", title: url }, content) : null;
}

export function shortUrl(url) {
  const text = url.replace(/^https?:\/\/(www\.)?/, "").replace(/\/$/, "");
  return text.length <= 42 ? text : `${text.slice(0, 26)}…${text.slice(-14)}`;
}

/** `…/radio/README.md`: the end of a path is what tells the files apart. */
export function shortPath(path) {
  const parts = path.split("/");
  return path.length <= 30 || parts.length < 4 ? path : `…/${parts.slice(-2).join("/")}`;
}

function path(text, act, label) {
  const whole = text.replace(/^file:\/\//, "");
  return el("button.path", { title: whole, onclick: (event) => act.path(whole, event) }, label ?? shortPath(whole));
}
