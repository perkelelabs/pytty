//! The row of an option that is a share of the screen or a number of rows or columns
//! (`OptionKind::PercentOrCount`: `hotkey.height`, `hotkey.width`): a spin row for the
//! number, a drop-down for the unit ("%" or "rows") and a reset button. An option that the
//! config does not set shows its default (for the hotkey window: the default of the selected
//! position) and has no reset button. A value in the file that pytty skips shows the default
//! with the reset button, which removes the value.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use pytty_core::config::schema::{COUNTS, PERCENTS};
use pytty_core::config::{ConfigOption, ConfigValue, OptionKind, PercentOrCount};

use super::app::with_ws;
use super::preferences::current_value;

/// The tooltip and the accessible name of the reset button.
const RESET: &str = "Reset to the Default";

pub struct ExtentRow {
    pub row: adw::SpinRow,
    key: String,
    /// "%" (0) or the unit of a number, such as "rows" (1).
    unit: gtk::DropDown,
    reset: gtk::Button,
    /// True while `update` sets the controls: their signals write nothing then.
    updating: Cell<bool>,
}

impl ExtentRow {
    pub fn new(option: &ConfigOption, commit: impl Fn(ConfigValue) + 'static) -> Rc<Self> {
        let OptionKind::PercentOrCount { unit } = option.kind else {
            unreachable!("an extent row is for a percentage or a count");
        };
        let row = adw::SpinRow::with_range(*PERCENTS.start() as f64, *PERCENTS.end() as f64, 1.0);
        row.set_title(option.title);
        row.set_subtitle(&option.help);
        let units = gtk::DropDown::from_strings(&["%", unit]);
        units.set_valign(gtk::Align::Center);
        units.update_property(&[gtk::accessible::Property::Label(&format!(
            "{} unit",
            option.title
        ))]);
        let reset = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text(RESET)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .visible(false)
            .build();
        reset.update_property(&[gtk::accessible::Property::Label(RESET)]);
        row.add_suffix(&units);
        row.add_suffix(&reset);
        let this = Rc::new(Self {
            row,
            key: option.key.clone(),
            unit: units,
            reset,
            updating: Cell::new(false),
        });
        let commit = Rc::new(commit);
        let weak = Rc::downgrade(&this);
        let write = commit.clone();
        this.row.connect_value_notify(move |_| {
            if let Some(this) = weak.upgrade().filter(|this| !this.updating.get()) {
                write(this.value());
            }
        });
        let weak = Rc::downgrade(&this);
        let write = commit.clone();
        this.unit.connect_selected_notify(move |_| {
            if let Some(this) = weak.upgrade().filter(|this| !this.updating.get()) {
                // The number stays, within the range of the new unit.
                this.updating.set(true);
                this.set_range();
                this.updating.set(false);
                write(this.value());
            }
        });
        this.reset
            .connect_clicked(move |_| commit(ConfigValue::Unset));
        this.update();
        this
    }

    /// Shows the value of the option in the config, else its default.
    pub fn update(&self) {
        let Some(option) = with_ws(|ws| ws.config().option(&self.key)) else {
            return;
        };
        let shown = PercentOrCount::from_value(current_value(&option));
        self.updating.set(true);
        let (unit, number) = match shown {
            Ok(PercentOrCount::Percent(percent)) => (0, f64::from(percent)),
            Ok(PercentOrCount::Count(count)) => (1, f64::from(count)),
            Err(_) => (0, *PERCENTS.end() as f64),
        };
        self.unit.set_selected(unit);
        self.set_range();
        self.row.set_value(number);
        // Also for a value that pytty skips: the button removes it from the file.
        let set = with_ws(|ws| ws.config().is_set(&self.key));
        self.reset
            .set_visible(option.value != ConfigValue::Unset || set);
        self.updating.set(false);
    }

    /// The range of the spin row for the selected unit.
    fn set_range(&self) {
        let range = if self.unit.selected() == 0 {
            PERCENTS
        } else {
            COUNTS
        };
        self.row.adjustment().set_lower(*range.start() as f64);
        self.row.adjustment().set_upper(*range.end() as f64);
        let value = self
            .row
            .value()
            .clamp(*range.start() as f64, *range.end() as f64);
        self.row.set_value(value);
    }

    /// What the controls show, as the option writes it.
    fn value(&self) -> ConfigValue {
        let number = self.row.value().round() as i64;
        match self.unit.selected() {
            0 => ConfigValue::Text(format!("{number}%")),
            _ => ConfigValue::Integer(number),
        }
    }
}
