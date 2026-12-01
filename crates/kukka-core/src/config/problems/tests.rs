use std::path::{Path, PathBuf};

use super::*;
use crate::config::{Config, ConfigError, ConfigFile};

/// The problems of `text` as the settings window shows them.
fn problems(text: &str) -> Vec<ConfigProblem> {
    let config =
        Config::parse(text, Some(Path::new("c.toml"))).unwrap_or_else(|e| panic!("{text}: {e}"));
    config
        .load_problems()
        .iter()
        .map(|problem| config.problem(problem))
        .collect()
}

/// The one problem of `text`.
fn problem(text: &str) -> ConfigProblem {
    let mut problems = problems(text);
    assert_eq!(problems.len(), 1, "{text}: {problems:?}");
    problems.remove(0)
}

/// Each kind of fault: the label of its button, what the button removes, and the question
/// before a fix that removes settings without a fault.
#[test]
fn each_fault_has_a_fix_that_says_what_goes() {
    let reset = "Reset to the Default";
    for (text, label, description, heading) in [
        (
            "colour = \"red\"\n",
            "Remove",
            "Remove `colour = \"red\"`",
            None,
        ),
        (
            "[fonts]\nsize = 3\nfamily = \"Mono\"\n",
            "Remove",
            "Remove the section [fonts] (2 settings)",
            Some("Remove [fonts]?"),
        ),
        (
            "[fonts]\n",
            "Remove",
            "Remove the empty section [fonts]",
            None,
        ),
        (
            "[font]\nsise = 12\n",
            "Remove",
            "Remove `sise = 12` from [font]",
            None,
        ),
        (
            "[hotkey]\nsize = 40\n",
            "Remove",
            "Remove `size = 40` from [hotkey]",
            None,
        ),
        (
            "[profiles.work]\ncolour = \"red\"\n",
            "Remove",
            "Remove `colour = \"red\"` from [profiles.work]",
            None,
        ),
        (
            "[profiles.\"My Work\".colors]\nforegound = \"red\"\n",
            "Remove",
            "Remove `foregound = \"red\"` from [profiles.\"My Work\".colors]",
            None,
        ),
        (
            "[[triggers]]\nregex = 'x'\naction = \"mark\"\ncolr = 1\n",
            "Remove",
            "Remove trigger 1 (3 settings)",
            Some("Remove trigger 1?"),
        ),
        // Only the faulty setting goes with the item: no question.
        (
            "[[triggers]]\ncolr = 1\n",
            "Remove",
            "Remove trigger 1 (1 setting)",
            None,
        ),
        (
            "[[links.rules]]\nname = \"x\"\nregex = 'x'\nurl2 = \"u\"\n",
            "Remove",
            "Remove link rule 1 (3 settings)",
            Some("Remove link rule 1?"),
        ),
        (
            "[[links.open]]\nkind = \"web\"\nprogram = \"x\"\nurl = \"u\"\n",
            "Remove",
            "Remove rule 1 of Open Links (3 settings)",
            Some("Remove rule 1 of Open Links?"),
        ),
        (
            "[profiles.work]\nwhen = [{ host = \"prod*\", usr = \"root\" }]\n",
            "Remove",
            "Remove rule 1 of [profiles.work] (2 settings)",
            Some("Remove rule 1 of [profiles.work]?"),
        ),
        (
            "[keybindings]\n\"ctrl+t\" = 5\n",
            "Remove",
            "Remove `\"ctrl+t\" = 5` from [keybindings]",
            None,
        ),
        (
            "[font]\nsize = \"big\"\n",
            reset,
            "Remove `size = \"big\"` from [font]",
            None,
        ),
        (
            "[font]\nsize = 100\n",
            reset,
            "Remove `size = 100` from [font]",
            None,
        ),
        (
            "[window]\ncolumns = 70000\n",
            reset,
            "Remove `columns = 70000` from [window]",
            None,
        ),
        (
            "[terminal]\ncursor_style = \"triangle\"\n",
            reset,
            "Remove `cursor_style = \"triangle\"` from [terminal]",
            None,
        ),
        (
            "[hotkey]\nheight = \"40\"\n",
            reset,
            "Remove `height = \"40\"` from [hotkey]",
            None,
        ),
        ("hotkey = 5\n", "Remove", "Remove `hotkey = 5`", None),
        (
            "[terminal]\nenv = { A = 5, B = \"x\" }\n",
            "Remove",
            "Remove `A = 5` from [terminal.env]",
            None,
        ),
        (
            "[profiles.work]\nfont_size = 100\n",
            "Reset to the General Setting",
            "Remove `font_size = 100` from [profiles.work]",
            None,
        ),
        (
            "[[triggers]]\nregex = 'x'\naction = \"notfiy\"\n",
            "Remove",
            "Remove trigger 1 (2 settings)",
            Some("Remove trigger 1?"),
        ),
        (
            "[colors]\npalette_overrides = { 300 = \"#ffffff\", 1 = \"#000000\" }\n",
            "Remove",
            "Remove `300 = \"#ffffff\"` from [colors.palette_overrides]",
            None,
        ),
        (
            "[font]\nfallback = [\"A\", 5]\n",
            reset,
            "Remove `fallback = [\"A\", 5]` from [font]",
            None,
        ),
    ] {
        let problem = problem(text);
        let fix = problem.fix.unwrap_or_else(|| panic!("{text}: no fix"));
        assert_eq!(fix.label, label, "{text}");
        assert_eq!(fix.resets(), label.starts_with("Reset"), "{text}");
        assert_eq!(fix.description, description, "{text}");
        assert_eq!(
            fix.confirm.as_ref().map(|c| c.heading.as_str()),
            heading,
            "{text}"
        );
        if let Some(confirm) = fix.confirm {
            assert_eq!(confirm.accept, "Remove", "{text}");
        }
    }
}

/// The question names each setting that goes and says how to keep them.
#[test]
fn the_question_names_what_goes_and_how_to_keep_it() {
    let fix = problem("[fonts]\nsize = 3\nfamily = \"Mono\"\n")
        .fix
        .unwrap();
    assert_eq!(
        fix.confirm.unwrap().body,
        "[fonts] and its 2 settings go from the configuration file: family = \"Mono\", size = 3. \
         To keep the settings, open the configuration file and correct the name of the section. \
         This cannot be undone."
    );
    let fix = problem("[[triggers]]\nregex = 'x'\naction = \"mark\"\ncolr = 1\n")
        .fix
        .unwrap();
    assert_eq!(
        fix.confirm.unwrap().body,
        "Trigger 1 and its 3 settings go from the configuration file: action = \"mark\", \
         colr = 1, regex = \"x\". To keep the trigger, open the configuration file and correct \
         `colr`. This cannot be undone."
    );
    let many = "[fonts]\na = 1\nb = 2\nc = 3\nd = 4\ne = 5\nf = 6\ng = { h = 7 }\n";
    let body = problem(many).fix.unwrap().confirm.unwrap().body;
    assert!(
        body.starts_with(
            "[fonts] and its 7 settings go from the configuration file: a = 1, b = 2, c = 3, \
             d = 4, e = 5 and 2 more."
        ),
        "{body}"
    );
}

/// The problem list says the problem in the words of the banner, where it is and what the
/// fix removes.
#[test]
fn a_problem_has_the_words_of_the_banner_and_its_line() {
    let problem = problem("[window]\nrows = 30\n\n[hotkey]\nsize = 40\n");
    assert_eq!(
        problem.text(),
        "c.toml:5:1: unknown setting `size` in [hotkey]: kukka ignores it; use height and width in its place"
    );
    assert_eq!(
        problem.title(),
        "Unknown setting `size` in [hotkey]: kukka ignores it; use height and width in its place"
    );
    assert_eq!(problem.subtitle().as_deref(), Some("Line 5: `size = 40`"));
    let section = self::problem("[fonts]\nsize = 3\n");
    assert_eq!(
        section.subtitle().as_deref(),
        Some("Line 1: [fonts] (1 setting)")
    );
    let item = self::problem("[[triggers]]\nregex = 'x'\naction = \"notfiy\"\n");
    assert_eq!(
        item.subtitle().as_deref(),
        Some("Line 3: trigger 1 (2 settings)")
    );
}

/// A problem leads to the row of its option; a warning that is not a skipped entry has no fix.
#[test]
fn a_problem_names_its_option() {
    for (text, option) in [
        ("[font]\nsize = \"big\"\n", Some("font.size")),
        ("[terminal]\nenv = { A = 5 }\n", Some("terminal.env")),
        (
            "[profiles.work]\nfont_size = 100\n",
            Some("profiles.work.font_size"),
        ),
        (
            "[colors]\npalette_overrides = { 300 = \"#ffffff\" }\n",
            Some("colors.palette_overrides"),
        ),
        ("[hotkey]\nsize = 40\n", None),
        ("[keybindings]\n\"ctrl+t\" = 5\n", None),
        ("[[triggers]]\nregex = 'x'\naction = \"notfiy\"\n", None),
    ] {
        assert_eq!(problem(text).option.as_deref(), option, "{text}");
    }
    let config = Config::from_toml("default_profile = \"Petrus\"\n").unwrap();
    let warnings = config.diagnostics(crate::Platform::Linux);
    let missing = config.problem(&warnings[0]);
    assert_eq!(missing.fix, None, "not a skipped entry");
    assert_eq!(missing.option.as_deref(), Some("default_profile"));
}

/// The banner has the fix of its first problem. With one problem it opens the file; with
/// more it shows the problem list.
#[test]
fn the_banner_offers_the_fix_of_its_first_problem() {
    assert_eq!(ProblemBanner::of(&[]), None);
    let both = problems("[hotkey]\nsize = 40\n\n[font]\nsize = \"big\"\n");
    let banner = ProblemBanner::of(&both).unwrap();
    assert_eq!(
        banner.text,
        format!("{} (and 1 more)", both[0].text()),
        "the first problem and a count"
    );
    assert_eq!(banner.fix.as_ref().map(|f| f.label), Some("Remove"));
    assert_eq!(banner.more, BannerMore::ShowProblems);
    assert_eq!(banner.more.label(), "Show Problems");

    let one = ProblemBanner::of(&both[1..]).unwrap();
    assert_eq!(one.text, both[1].text());
    assert_eq!(one.fix.map(|f| f.label), Some("Reset to the Default"));
    assert_eq!(one.more, BannerMore::OpenConfiguration);
    assert_eq!(one.more.label(), "Open Configuration");
}

struct TempFile {
    dir: PathBuf,
    path: PathBuf,
}

impl TempFile {
    fn new(name: &str, text: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("kukka-problems-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        Self { dir, path }
    }

    fn file(&self) -> ConfigFile {
        ConfigFile::new(self.path.clone())
    }

    fn text(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap()
    }

    fn write(&self, text: &str) {
        std::fs::write(&self.path, text).unwrap();
    }

    /// The fixes of the problems of the file as it is now, in file order.
    fn fixes(&self) -> Vec<ProblemFix> {
        let config = self.file().load().unwrap();
        config
            .load_problems()
            .iter()
            .filter_map(|problem| config.problem(problem).fix)
            .collect()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The fix removes the line of the entry, also the comment at its end. The comments and
/// blank lines above it and the rest of the file stay as they are.
#[test]
fn a_fix_removes_only_its_line_and_keeps_the_comments() {
    for (name, text, fixed) in [
        (
            "middle",
            "# kukka\n[hotkey]\n# The hotkey window\nsize = 40   # old key\nposition = \"bottom\"\n\n[font]\n# Bigger\nsize = 15\n",
            "# kukka\n[hotkey]\n# The hotkey window\nposition = \"bottom\"\n\n[font]\n# Bigger\nsize = 15\n",
        ),
        (
            "last-of-section",
            "[hotkey]\nposition = \"bottom\"\n# old\nsize = 40\n\n[window]\nrows = 30\n",
            "[hotkey]\nposition = \"bottom\"\n# old\n\n[window]\nrows = 30\n",
        ),
        (
            "only-entry",
            "[hotkey]\nsize = 40\n\n[window]\nrows = 30\n",
            "[hotkey]\n\n[window]\nrows = 30\n",
        ),
        (
            "end-of-file",
            "[font]\nsize = 15\n\n[hotkey]\n# old\nsize = 40\n# end\n",
            "[font]\nsize = 15\n\n[hotkey]\n# old\n# end\n",
        ),
        (
            "top-level",
            "# my config\ncolour = \"red\"\n\n[font]\nsize = 15\n",
            "# my config\n\n[font]\nsize = 15\n",
        ),
        (
            "blank-line",
            "[window]\nrows = 30\n\nopactiy = 0.9\ncolumns = 100\n",
            "[window]\nrows = 30\n\ncolumns = 100\n",
        ),
        (
            "indented",
            "[window]\n  rows = 30\n  # typo\n  opactiy = 0.9\n  columns = 100\n",
            "[window]\n  rows = 30\n  # typo\n  columns = 100\n",
        ),
        (
            "wrong-value",
            "[font]\n# big\nsize = \"big\"\nweight = 500\n",
            "[font]\n# big\nweight = 500\n",
        ),
        (
            "inline-table",
            "[terminal]\nenv = { A = 5, B = \"x\" }\n",
            "[terminal]\nenv = { B = \"x\" }\n",
        ),
        (
            "dotted-key-after",
            "[profiles.work]\n# work\ncolour = \"red\"\ncolors.foreground = \"#ffffff\"\n",
            "[profiles.work]\n# work\ncolors.foreground = \"#ffffff\"\n",
        ),
        (
            "nested-table",
            "[profiles.work]\nbadge = \"W\"\n\n[profiles.work.colors]\n# mine\nforegound = \"#ffffff\"\nbackground = \"#000000\"\n",
            "[profiles.work]\nbadge = \"W\"\n\n[profiles.work.colors]\n# mine\nbackground = \"#000000\"\n",
        ),
    ] {
        let file = TempFile::new(name, text);
        let fixes = file.fixes();
        assert_eq!(fixes.len(), 1, "{name}");
        let config = file
            .file()
            .fix(&fixes[0])
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(file.text(), fixed, "{name}");
        assert!(config.load_problems().is_empty(), "{name}");
        assert_eq!(config, Config::from_toml(fixed).unwrap(), "{name}");
    }
}

/// A section goes with its settings; an item of a list goes as a whole and the other items
/// stay. The comments above them stay.
#[test]
fn a_fix_removes_a_section_or_an_item() {
    for (name, text, fixed) in [
        (
            "section",
            "[font]\nsize = 15\n\n# typo\n[fonts]\nsize = 3\nfamily = \"Mono\"\n\n[window]\nrows = 30\n",
            "[font]\nsize = 15\n\n# typo\n\n[window]\nrows = 30\n",
        ),
        (
            "trigger",
            "[[triggers]]\nregex = 'error'\naction = \"highlight\"\n\n# typo below\n[[triggers]]\nregex = 'x'\naction = \"notfiy\"\n\n[[triggers]]\nregex = 'y'\naction = \"mark\"\n",
            "[[triggers]]\nregex = 'error'\naction = \"highlight\"\n\n# typo below\n\n[[triggers]]\nregex = 'y'\naction = \"mark\"\n",
        ),
        (
            "last-trigger",
            "[font]\nsize = 15\n\n[[triggers]]\nregex = 'x'\ncolr = 1\n",
            "[font]\nsize = 15\n",
        ),
        (
            "inline-rule",
            "[profiles.work]\nwhen = [{ usr = \"root\" }, { host = \"db\" }]\n",
            "[profiles.work]\nwhen = [{ host = \"db\" }]\n",
        ),
    ] {
        let file = TempFile::new(name, text);
        let fixes = file.fixes();
        assert_eq!(fixes.len(), 1, "{name}");
        let config = file
            .file()
            .fix(&fixes[0])
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(file.text(), fixed, "{name}");
        assert!(config.load_problems().is_empty(), "{name}");
    }
}

/// A fix acts on the file as it is now, and only when the entry at that place is still the
/// faulty entry of the problem. Else it writes nothing.
#[test]
fn a_fix_never_removes_another_entry() {
    let changed = |name: &str, before: &str, now: &str| {
        let file = TempFile::new(name, before);
        let fix = file.fixes().remove(0);
        file.write(now);
        let result = file.file().fix(&fix);
        assert!(
            matches!(result, Err(ConfigError::Changed)),
            "{name}: {result:?}"
        );
        assert_eq!(file.text(), now, "{name}: nothing written");
    };
    changed(
        "other-value",
        "[hotkey]\nsize = 40\n",
        "[hotkey]\nsize = 50\n",
    );
    changed(
        "entry-gone",
        "[hotkey]\nsize = 40\n",
        "[hotkey]\nposition = \"top\"\n",
    );
    changed(
        "corrected",
        "[font]\nsize = \"big\"\n",
        "[font]\nsize = 14\n",
    );
    // Another window removed the first trigger: the faulty one is the first item now.
    changed(
        "item-moved",
        "[[triggers]]\nregex = 'a'\naction = \"mark\"\n\n[[triggers]]\nregex = 'b'\naction = \"notfiy\"\n",
        "[[triggers]]\nregex = 'b'\naction = \"notfiy\"\n",
    );
    // A new item before it: the second item is another faulty trigger now.
    changed(
        "other-item",
        "[[triggers]]\nregex = 'a'\naction = \"mark\"\n\n[[triggers]]\nregex = 'b'\naction = \"notfiy\"\n",
        "[[triggers]]\nregex = 'new'\naction = \"mark\"\n\n[[triggers]]\nregex = 'c'\naction = \"notfiy\"\n\n[[triggers]]\nregex = 'b'\naction = \"notfiy\"\n",
    );
    changed(
        "section-grew",
        "[fonts]\nsize = 3\n",
        "[fonts]\nsize = 3\nfamily = \"Mono\"\n",
    );

    let file = TempFile::new("syntax", "[hotkey]\nsize = 40\n");
    let fix = file.fixes().remove(0);
    file.write("[hotkey]\nsize = 40\n[window\n");
    assert!(matches!(file.file().fix(&fix), Err(ConfigError::Parse(_))));
    assert_eq!(file.text(), "[hotkey]\nsize = 40\n[window\n");

    let file = TempFile::new("deleted", "[hotkey]\nsize = 40\n");
    let fix = file.fixes().remove(0);
    std::fs::remove_file(&file.path).unwrap();
    assert!(matches!(file.file().fix(&fix), Err(ConfigError::Changed)));
    assert!(!file.path.exists(), "no file made");

    // The same fix two times (two windows): the second finds the entry gone.
    let file = TempFile::new("twice", "[hotkey]\nsize = 40\nposition = \"top\"\n");
    let fix = file.fixes().remove(0);
    file.file().fix(&fix).unwrap();
    assert!(matches!(file.file().fix(&fix), Err(ConfigError::Changed)));
    assert_eq!(file.text(), "[hotkey]\nposition = \"top\"\n");
}
