//! Dialogs of fields an extension opens with `app.prompt`, which ask the person for values and
//! hand them to the extension once they're submitted.
//!
//! scratchetti keeps the fields' values while the dialog is open, so an extension only says what
//! to ask and what to do with the answer:
//!
//! ```lua
//! app.prompt({
//!     title = "New Sticker",
//!     fields = {
//!         { key = "text", label = "Text", value = "hello" },
//!         { key = "size", label = "Size", value = 24, min = 8, max = 48, step = 1 },
//!         { key = "color", label = "Color", choices = { "gold", "sky" } },
//!         { key = "spin", label = "Spin", value = true },
//!     },
//!     validate = function(values) return if values.text == "" then "Say something." else nil end,
//! }, function(values) ... end)
//! ```

use wingine::{
    gui::egui,
    lua::mlua::{self, Function, Lua, Table, Value},
};
use wingine_editor::theme;

use super::api::{ExtId, check_keys};

/// A dialog of fields an extension opened.
pub struct Prompt {
    pub id: u64,
    pub owner: ExtId,
    title: String,
    message: Option<String>,
    fields: Vec<Field>,
    /// The labels of its buttons.
    submit: String,
    cancel: String,
    /// What says what's wrong with the values, if anything, before they're submitted.
    pub validate: Option<Function>,
    /// What's given the values once they're submitted.
    pub submitted: Function,
    /// What's called if the person cancels.
    pub cancelled: Option<Function>,
    /// Why the values weren't submitted, as `validate` said.
    pub problem: Option<String>,
    /// Whether its first field has been given the keyboard.
    focused: bool,
}

#[derive(Debug, PartialEq)]
struct Field {
    key: String,
    label: String,
    hint: Option<String>,
    value: FieldValue,
}

#[derive(Debug, PartialEq)]
enum FieldValue {
    Text(String),
    Multiline(String),
    Number {
        value: f64,
        min: Option<f64>,
        max: Option<f64>,
        step: Option<f64>,
    },
    Checkbox(bool),
    Choice {
        choices: Vec<String>,
        selected: usize,
    },
}

/// How the person answered a prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Submit,
    Cancel,
}

const KINDS: [&str; 5] = ["text", "multiline", "number", "checkbox", "choice"];

impl Prompt {
    /// The prompt `owner` opens with `options`, giving the values to `submitted`.
    pub fn read(id: u64, owner: ExtId, options: &Table, submitted: Function) -> mlua::Result<Self> {
        check_keys(
            options,
            "a prompt",
            &[
                "title",
                "message",
                "fields",
                "submit",
                "cancel",
                "validate",
                "cancelled",
            ],
        )?;
        let title: Option<String> = options.get("title")?;
        let title = title.ok_or_else(|| mlua::Error::runtime("a prompt needs a title"))?;
        let mut fields: Vec<Field> = Vec::new();
        if let Some(list) = options.get::<Option<Table>>("fields")? {
            for (i, field) in list.sequence_values::<Table>().enumerate() {
                let field = Field::read(&field?)
                    .map_err(|err| mlua::Error::runtime(format!("field {}: {err}", i + 1)))?;
                if fields.iter().any(|other| other.key == field.key) {
                    return Err(mlua::Error::runtime(format!(
                        "a prompt has two fields whose key is \"{}\"",
                        field.key
                    )));
                }
                fields.push(field);
            }
        }
        Ok(Self {
            id,
            owner,
            title,
            message: options.get("message")?,
            fields,
            submit: options
                .get::<Option<String>>("submit")?
                .unwrap_or_else(|| "OK".into()),
            cancel: options
                .get::<Option<String>>("cancel")?
                .unwrap_or_else(|| "Cancel".into()),
            validate: options.get("validate")?,
            submitted,
            cancelled: options.get("cancelled")?,
            problem: None,
            focused: false,
        })
    }

    /// The fields' values, by their keys, in `lua`.
    pub fn values(&self, lua: &Lua) -> mlua::Result<Table> {
        let values = lua.create_table()?;
        for field in &self.fields {
            match &field.value {
                FieldValue::Text(text) | FieldValue::Multiline(text) => {
                    values.set(field.key.as_str(), text.as_str())?;
                }
                FieldValue::Number { value, .. } => values.set(field.key.as_str(), *value)?,
                FieldValue::Checkbox(checked) => values.set(field.key.as_str(), *checked)?,
                FieldValue::Choice { choices, selected } => {
                    values.set(field.key.as_str(), choices[*selected].as_str())?;
                }
            }
        }
        Ok(values)
    }

    /// Shows the prompt over everything else, and returns how the person answered it, if they
    /// have: Enter in a field of one line submits it, as its button does, and Escape or a click
    /// outside it cancels it, as its other button does.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<Answer> {
        let id = egui::Id::unique(("scratchetti prompt", self.id));
        let mut answer = None;
        let shown = egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(&self.title);
            if let Some(message) = &self.message {
                ui.label(message);
            }
            ui.add_space(6.0);
            let mut entered = false;
            egui::Grid::new(id.with("fields"))
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    for (i, field) in self.fields.iter_mut().enumerate() {
                        ui.label(&field.label);
                        // Named as its label says, as screen readers and tests find it.
                        let response = field.ui(ui, id.with(i)).accessible_name(&field.label);
                        if i == 0 && !self.focused {
                            response.request_focus();
                        }
                        let one_line = matches!(field.value, FieldValue::Text(_));
                        if one_line
                            && response.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        {
                            entered = true;
                        }
                        ui.end_row();
                    }
                });
            self.focused = true;
            if let Some(problem) = &self.problem {
                ui.colored_label(theme::ERROR, problem);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(&self.submit).clicked() || entered {
                    answer = Some(Answer::Submit);
                }
                if ui.button(&self.cancel).clicked() {
                    answer = Some(Answer::Cancel);
                }
            });
        });
        if answer.is_none() && shown.should_close() {
            answer = Some(Answer::Cancel);
        }
        answer
    }
}

impl Field {
    fn read(table: &Table) -> mlua::Result<Self> {
        check_keys(
            table,
            "a field",
            &[
                "key", "label", "kind", "value", "hint", "min", "max", "step", "choices",
            ],
        )?;
        let key: Option<String> = table.get("key")?;
        let key = key.ok_or_else(|| mlua::Error::runtime("a field needs a key"))?;
        let label = table
            .get::<Option<String>>("label")?
            .unwrap_or_else(|| key.clone());
        let value: Value = table.get("value")?;
        let choices: Option<Vec<String>> = table.get("choices")?;
        let kind = match table.get::<Option<String>>("kind")? {
            Some(kind) => kind,
            None if choices.is_some() => "choice".into(),
            None => match value {
                Value::Integer(_) | Value::Number(_) => "number".into(),
                Value::Boolean(_) => "checkbox".into(),
                _ => "text".into(),
            },
        };
        let wrong = |what: &str| {
            mlua::Error::runtime(format!(
                "the {kind} field \"{key}\" takes {what}, not a {}",
                value.type_name()
            ))
        };
        let value = match kind.as_str() {
            "text" | "multiline" => {
                let text = match &value {
                    Value::Nil => String::new(),
                    Value::String(text) => text.to_str()?.to_owned(),
                    _ => return Err(wrong("a string")),
                };
                if kind == "text" {
                    FieldValue::Text(text)
                } else {
                    FieldValue::Multiline(text)
                }
            }
            "number" => {
                let min: Option<f64> = table.get("min")?;
                let max: Option<f64> = table.get("max")?;
                let step: Option<f64> = table.get("step")?;
                if step.is_some_and(|step| !(step.is_finite() && step > 0.0)) {
                    return Err(mlua::Error::runtime(format!(
                        "the number field \"{key}\" takes a step above 0"
                    )));
                }
                let given = match value {
                    Value::Nil => min.unwrap_or(0.0),
                    Value::Integer(number) => number as f64,
                    Value::Number(number) => number,
                    _ => return Err(wrong("a number")),
                };
                let value = given
                    .max(min.unwrap_or(f64::NEG_INFINITY))
                    .min(max.unwrap_or(f64::INFINITY));
                FieldValue::Number {
                    value,
                    min,
                    max,
                    step,
                }
            }
            "checkbox" => FieldValue::Checkbox(match value {
                Value::Nil => false,
                Value::Boolean(checked) => checked,
                _ => return Err(wrong("a boolean")),
            }),
            "choice" => {
                let choices = choices
                    .filter(|choices| !choices.is_empty())
                    .ok_or_else(|| {
                        mlua::Error::runtime(format!(
                            "the choice field \"{key}\" needs a list of choices"
                        ))
                    })?;
                let selected = match &value {
                    Value::Nil => 0,
                    Value::String(chosen) => {
                        let chosen = chosen.to_str()?;
                        choices
                            .iter()
                            .position(|choice| *choice == *chosen)
                            .ok_or_else(|| {
                                mlua::Error::runtime(format!(
                                    "the choice field \"{key}\" has no choice \"{}\"",
                                    &*chosen
                                ))
                            })?
                    }
                    _ => return Err(wrong("one of its choices")),
                };
                FieldValue::Choice { choices, selected }
            }
            other => {
                return Err(mlua::Error::runtime(format!(
                    "a field's kind is one of {}, not \"{other}\"",
                    KINDS.join(", ")
                )));
            }
        };
        Ok(Self {
            key,
            label,
            hint: table.get("hint")?,
            value,
        })
    }

    fn ui(&mut self, ui: &mut egui::Ui, id: egui::Id) -> egui::Response {
        let hint = self.hint.as_deref().unwrap_or_default();
        match &mut self.value {
            FieldValue::Text(text) => ui.add(
                egui::TextEdit::singleline(text)
                    .id(id)
                    .hint_text(hint)
                    .desired_width(240.0),
            ),
            FieldValue::Multiline(text) => ui.add(
                egui::TextEdit::multiline(text)
                    .id(id)
                    .hint_text(hint)
                    .desired_rows(3)
                    .desired_width(240.0),
            ),
            FieldValue::Number {
                value,
                min,
                max,
                step,
            } => {
                let speed = step.unwrap_or(if value.fract() == 0.0 { 1.0 } else { 0.1 });
                let mut drag = egui::DragValue::new(value)
                    .speed(speed)
                    .range(min.unwrap_or(f64::NEG_INFINITY)..=max.unwrap_or(f64::INFINITY));
                if step.is_some_and(|step| step.fract() == 0.0) {
                    drag = drag.fixed_decimals(0);
                }
                ui.add(drag)
            }
            FieldValue::Checkbox(checked) => ui.checkbox(checked, ""),
            FieldValue::Choice { choices, selected } => {
                egui::ComboBox::from_id_salt(id)
                    .selected_text(choices[*selected].as_str())
                    .show_ui(ui, |ui| {
                        for (i, choice) in choices.iter().enumerate() {
                            ui.selectable_value(selected, i, choice.as_str());
                        }
                    })
                    .response
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(lua: &Lua, source: &str) -> mlua::Result<Prompt> {
        let options: Table = lua.load(source).eval()?;
        let submitted = lua.create_function(|_, ()| Ok(()))?;
        Prompt::read(1, 1, &options, submitted)
    }

    #[test]
    fn fields_take_their_kinds_from_their_values() {
        let lua = Lua::new();
        let prompt = prompt(
            &lua,
            r#"{
                title = "New",
                fields = {
                    { key = "name", value = "hero" },
                    { key = "size", value = 99, min = 1, max = 64, step = 1 },
                    { key = "spin", value = true },
                    { key = "color", choices = { "red", "blue" }, value = "blue" },
                    { key = "notes", kind = "multiline" },
                },
            }"#,
        )
        .unwrap();
        let values = prompt.values(&lua).unwrap();
        assert_eq!(values.get::<String>("name").unwrap(), "hero");
        assert_eq!(values.get::<f64>("size").unwrap(), 64.0, "kept to its max");
        assert!(values.get::<bool>("spin").unwrap());
        assert_eq!(values.get::<String>("color").unwrap(), "blue");
        assert_eq!(values.get::<String>("notes").unwrap(), "");
        assert_eq!(prompt.fields[0].label, "name", "labelled by its key");
    }

    #[test]
    fn wrong_fields_say_what_is_wrong() {
        let lua = Lua::new();
        for (source, says) in [
            ("{ fields = {} }", "needs a title"),
            (
                "{ title = 't', fields = { { label = 'x' } } }",
                "needs a key",
            ),
            (
                "{ title = 't', fields = { { key = 'a' }, { key = 'a' } } }",
                "two fields",
            ),
            (
                "{ title = 't', fields = { { key = 'a', kind = 'slider' } } }",
                "not \"slider\"",
            ),
            (
                "{ title = 't', fields = { { key = 'a', choices = { 'x' }, value = 'y' } } }",
                "no choice \"y\"",
            ),
            (
                "{ title = 't', fields = { { key = 'a', kind = 'number', value = 'big' } } }",
                "takes a number",
            ),
            ("{ title = 't', colour = 'red' }", "no option `colour`"),
        ] {
            let err = prompt(&lua, source).err().unwrap().to_string();
            assert!(err.contains(says), "{source}: {err}");
        }
    }
}
