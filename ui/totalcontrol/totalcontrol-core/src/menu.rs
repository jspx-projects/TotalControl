//! Generic menu definitions: capability-gated choice lists and
//! settings-page menu emission.
//!
//! A menu definition is derived by TCS for the served unit
//! (TOTALCONTROL-CLIENT-SPEC §9.1).  Choice lists start from a
//! superset in code and are gated by a capability mask the device
//! profile supplies.  The same mechanism serves every menu that
//! populates a selection list from device capabilities; the ARC
//! menus are its first consumer.

use serde_json::{json, Value};

use crate::arc_commands::ARC_COMMANDS;
use crate::profile::{DeviceProfile, ProfileId};
use crate::program_keys::{
    KeyAssignment, ProgramKeysConfig, DEVICE_DEFAULTS, DEVICE_EXTRA_DEFAULTS, MODE_DISABLE,
    MODE_ENABLE, MODE_PUSH, MODE_TOGGLE, PC_DEFAULTS,
};

/// One entry of a choice superset before gating.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupersetChoice {
    /// The stored choice value. Opaque to the client.
    pub value: &'static str,
    /// The rendered label.
    pub label: &'static str,
    /// Capability bit word tested against the profile mask.
    pub mask: u32,
    /// Rendered with an unavailable mark; writes are refused.
    pub unavailable: bool,
}

/// Gate a superset by a capability mask into client choice objects.
/// An entry survives when its mask word intersects the profile mask.
pub fn choices_from_superset(superset: &[SupersetChoice], capability_mask: u32) -> Vec<Value> {
    superset
        .iter()
        .filter(|entry| entry.mask & capability_mask != 0)
        .map(|entry| {
            let mut choice = json!({ "value": entry.value, "label": entry.label });
            if entry.unavailable {
                choice["unavailable"] = json!(true);
            }
            choice
        })
        .collect()
}

/// The ARC command capability mask of one profile, as the reference
/// host computes it per product: one product bit, plus the
/// generation bit where the reference host sets it.
/// `generation` is the unit's generation byte; `0xff` reads as a
/// current unit when the backend does not report one.
pub fn arc_command_mask(profile: ProfileId, generation: u8) -> u32 {
    let product = profile.tmfx_product();
    let mut mask: u32 = match product {
        0x04 => 0x40000,
        0x05 => 0x20000,
        0x06 => 0x80000,
        0x07 => 0x100000,
        0x08 => 0x200000,
        0x0a => 0x800000,
        0x1b | 0x1d => 0x2000000,
        0x1c | 0x1f | 0x28 => 0x4000000,
        0x24 | 0x25 => 0x20000000,
        0x26 => 0x40000000,
        0x2b => 0x80000000,
        _ => 0x10000,
    };
    let generation_bit = match product {
        0x07 => generation >= 0x20,
        0x08 => generation >= 0x35,
        0x0a | 0x25 => generation >= 0x1c,
        0x1c => generation >= 0x2f,
        0x1f => generation >= 0x0f,
        0x28 => generation >= 10,
        _ => true,
    };
    if generation_bit {
        mask |= 0x1000;
    }
    mask
}

/// The device-dialog kind field of the reference host (dialog+0x60):
/// 4 for the USBH19-generation products, 5 for product 43, else 0.
/// Generation is the model generation byte (vtable+0x18 result).
fn device_dialog_kind(product: u32, generation: u8) -> i32 {
    match product {
        0x25 | 0x28 => 4,
        0x1c if generation >= 0x2f => 4,
        0x1f if generation >= 0x0f => 4,
        8 if generation >= 0x35 => 4,
        0x2b => 5,
        _ => 0,
    }
}

/// How many class-0 modes the device dialog adds for one key:
/// index 0 of products 5/27/29 gets Toggle only; indices above 6
/// get three; otherwise six, or three for kind 4. The reference
/// host builds a seventh mode ("Push-off or-on") but never adds it.
fn device_class0_count(product: u32, generation: u8, index: usize) -> usize {
    if index == 0 && matches!(product, 5 | 27 | 29) {
        return 1;
    }
    if index > 6 {
        return 3;
    }
    match device_dialog_kind(product, generation) {
        0 | 5 => 6,
        _ => 3,
    }
}

/// Mode choices per descriptor class and bank, as stored mode
/// strings with their labels. The device bank follows the device
/// dialog's counted prefix; the PC bank offers all seven class-0
/// modes with the seventh labelled "Push-off on-or". Device class 3
/// offers Encoder only; the PC bank also offers Push Enc. The
/// stored string is opaque to the client.
fn mode_choices(
    device_bank: bool,
    class: u8,
    index: usize,
    product: u32,
    generation: u8,
) -> Vec<Value> {
    let modes: Vec<(&str, &str)> = match class {
        1 => vec![("toggle", "Toggle")],
        2 => vec![("load", "Load")],
        3 if device_bank => vec![("encoder", "Encoder")],
        3 => vec![("encoder", "Encoder"), ("push_enc", "Push Enc.")],
        _ => {
            let count = if device_bank {
                device_class0_count(product, generation, index)
            } else {
                7
            };
            let seventh = if device_bank {
                "Push-off or-on"
            } else {
                "Push-off on-or"
            };
            vec![
                ("toggle", "Toggle"),
                ("enable", "Enable"),
                ("disable", "Disable"),
                ("push", "Push"),
                ("push_or", "Push-Or"),
                ("push_off", "Push-Off"),
                ("push_off_or", seventh),
            ]
            .into_iter()
            .take(count)
            .collect()
        }
    };
    modes
        .iter()
        .map(|(value, label)| json!({ "value": value, "label": label }))
        .collect()
}

/// The executor mode byte for one stored mode string of one class.
pub fn mode_byte(class: u8, mode: &str) -> Option<u8> {
    let byte = match mode {
        "toggle" | "load" | "encoder" => 0,
        "enable" => 1,
        "disable" => MODE_DISABLE,
        "push" => MODE_PUSH,
        "push_or" => 4,
        "push_off" => 5,
        "push_off_or" => 6,
        "push_enc" if class == 3 => MODE_ENABLE,
        _ => return None,
    };
    Some(gated_mode_byte(class, byte))
}

/// The stored mode byte of one command class: classes 1 and 2 store
/// toggle mode only, class 3 stores the enable byte only, and class 0
/// stores the byte verbatim. Laws: TOTALCONTROL-CLIENT-SPEC section
/// on stored assignments.
pub fn gated_mode_byte(class: u8, byte: u8) -> u8 {
    match class {
        1 | 2 => 0,
        3 if byte == MODE_ENABLE => MODE_ENABLE,
        3 => 0,
        _ => byte,
    }
}

/// The stored mode string for one default assignment.
fn mode_str(class: u8, byte: u8) -> &'static str {
    match byte {
        MODE_ENABLE if class == 3 => "push_enc",
        MODE_ENABLE => "enable",
        MODE_DISABLE => "disable",
        MODE_PUSH => "push",
        0 if class == 2 => "load",
        _ => "toggle",
    }
}

/// The descriptor class for a stored command code string.
fn class_of_code(code_str: &str) -> u8 {
    ARC_COMMANDS
        .iter()
        .find(|command| command.code_str == code_str)
        .map(|command| command.class)
        .unwrap_or(0)
}

/// Whether this command code is an available assignment today.
/// Snapshot codes are available assignments (they are the bank
/// defaults); their execution is a server-layer scene action, not
/// a device write, so the device executor logs and skips them.
/// Commands with no executor path are marked unavailable and are
/// not offered, except as a row's current value.
fn executable(code: i16) -> bool {
    matches!(
        code,
        -1 | 23 | 26 | 34 | 36 | 39 | -30 | -27..=-20 | -13..=-10 | -83..=-80
    )
}

/// The encoder-function choice superset, gated by the profile mask.
/// The phones entries carry the Volume Phones descriptor masks, as
/// the reference host gates them.
fn encoder_choices(capability_mask: u32) -> Vec<Value> {
    let mut superset: Vec<SupersetChoice> = vec![SupersetChoice {
        value: "main_default",
        label: "Volume Main (Default)",
        mask: u32::MAX,
        unavailable: false,
    }];
    const PHONES_VALUES: [&str; 4] = ["phones1", "phones2", "phones3", "phones4"];
    for (offset, value) in PHONES_VALUES.iter().enumerate() {
        // Descriptors 74..=77 are Volume Phones 1..4.
        superset.push(SupersetChoice {
            value,
            label: ARC_COMMANDS[74 + offset].name,
            mask: ARC_COMMANDS[74 + offset].mask,
            unavailable: false,
        });
    }
    superset.extend([
        SupersetChoice { value: "none", label: "No function", mask: u32::MAX, unavailable: false },
        SupersetChoice { value: "main_0_1", label: "Volume Main (0.1 dB)", mask: u32::MAX, unavailable: false },
        SupersetChoice { value: "main_0_5", label: "Volume Main (0.5 dB)", mask: u32::MAX, unavailable: false },
        SupersetChoice { value: "main_totalcontrol", label: "Volume Main (TotalControl)", mask: u32::MAX, unavailable: false },
    ]);
    choices_from_superset(&superset, capability_mask)
}

fn assignment_setting(
    id: &str,
    label: &str,
    value_key: &str,
    command_choices: &[Value],
    mode_choices: &[Value],
) -> Value {
    json!({
        "id": id,
        "label": label,
        "element": "assignment_row",
        "command_value": format!("{value_key}.command"),
        "mode_value": format!("{value_key}.mode"),
        "command_choices": command_choices,
        "mode_choices": mode_choices,
    })
}

fn key_rows(
    labels: &[&str],
    value_key: &str,
    defaults: &[KeyAssignment],
    command_choices: &[Value],
    modes_by_index: &dyn Fn(usize, u8) -> Vec<Value>,
) -> Vec<Value> {
    labels
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let class = defaults
                .get(index)
                .map(|assignment| class_of_code(&assignment.code.to_string()))
                .unwrap_or(0);
            let modes = modes_by_index(index, class);
            // Unavailable commands are not offered. A row keeps its
            // own current command visible even when unavailable, so
            // the stored value always has a rendered choice.
            let current = defaults.get(index).map(|assignment| assignment.code.to_string());
            let offered: Vec<Value> = command_choices
                .iter()
                .filter(|choice| {
                    choice.get("unavailable").and_then(Value::as_bool) != Some(true)
                        || choice.get("value").and_then(Value::as_str)
                            == current.as_deref()
                })
                .cloned()
                .collect();
            assignment_setting(
                &format!("{value_key}_{index}"),
                label,
                &format!("{value_key}.{index}"),
                &offered,
                &modes,
            )
        })
        .collect()
}

/// Build the ARC menu definition and its default values for one
/// profile. The definition is the `menu` section of the `arc`
/// settings get; the defaults seed the page values.
pub fn arc_menu(profile: &DeviceProfile, generation: u8) -> (Value, Value) {
    arc_menu_masked(
        Some(arc_command_mask(profile.id, generation)),
        profile.id.tmfx_product(),
        generation,
    )
}

/// Device-bank fresh defaults for one capability mask.
/// A mask with either `0x2000000` or `0x30000` set replaces rows
/// 0 to 6 with the sentinel assignment (no function, toggle mode).
/// A mask with none of `0x40000`, `0x80000`, `0x200000`, or
/// `0x800000` set forces row 1 to toggle mode.
/// A mask with `0x200000` and the generation bit `0x1000` set
/// (current-generation product 8) seeds rows 0 to 6 in toggle
/// mode; their codes keep the defaults.
/// With no served unit (`None`) the unconditional defaults stand.
/// That offline seed is a TotalControl design choice: with no unit
/// served there is no fresh state to seed from.
fn device_defaults_for_mask(mask: Option<u32>) -> Vec<KeyAssignment> {
    let mut defaults: Vec<KeyAssignment> = DEVICE_DEFAULTS
        .iter()
        .copied()
        .chain(DEVICE_EXTRA_DEFAULTS)
        .collect();
    if let Some(mask) = mask {
        if mask & 0x203_0000 != 0 {
            for row in defaults.iter_mut().take(7) {
                *row = KeyAssignment {
                    code: -1,
                    mode: MODE_TOGGLE,
                };
            }
        }
        if mask & 0xac_0000 == 0 {
            defaults[1].mode = MODE_TOGGLE;
            defaults[0].code = -1;
            defaults[5].code = -1;
            defaults[6].code = -1;
        }
        if mask & 0x20_0000 != 0 && mask & 0x1000 != 0 {
            for row in defaults.iter_mut().take(7) {
                row.mode = MODE_TOGGLE;
            }
        }
    }
    defaults
}

/// Build the ARC menu definition without a served unit: every
/// superset choice is available. TCS emits this while no unit is
/// served so the assignment dialog stays available offline.
pub fn arc_menu_ungated() -> (Value, Value) {
    arc_menu_masked(None, 0, 0xff)
}

fn arc_menu_masked(mask: Option<u32>, product: u32, generation: u8) -> (Value, Value) {
    let superset: Vec<SupersetChoice> = ARC_COMMANDS
        .iter()
        .map(|command| SupersetChoice {
            value: command.code_str,
            label: command.name,
            mask: command.mask,
            unavailable: !executable(command.code),
        })
        .collect();
    let command_choices = choices_from_superset(&superset, mask.unwrap_or(u32::MAX));
    let device_modes = |index: usize, class: u8| {
        mode_choices(true, class, index, product, generation)
    };
    let pc_modes = |index: usize, class: u8| mode_choices(false, class, index, product, generation);

    let device_defaults: Vec<KeyAssignment> = device_defaults_for_mask(mask);
    let device_labels = [
        "Prog", "A", "B", "C", "D", "E", "F", "F4", "F5", "F6", "F7", "F8",
    ];
    let pc_labels = [
        "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "fs",
    ];

    let device_rows = key_rows(
        &device_labels,
        "assignments_device",
        &device_defaults,
        &command_choices,
        &device_modes,
    );
    let pc_rows = key_rows(
        &pc_labels,
        "assignments_pc",
        &PC_DEFAULTS,
        &command_choices,
        &pc_modes,
    );
    let (remote_rows, function_rows) = device_rows.split_at(7);
    let (key_rows_pc, footswitch_rows) = pc_rows.split_at(15);

    // The encoder setting carries its label above the listbox, as
    // in the reference host dialogs. The listbox starts in the
    // first stack and spans the first two stacks; the label above
    // it starts there too. The device tab's setting also carries
    // the Default action button beside the listbox; it resets
    // every device row and the encoder function.
    let encoder_setting = |id: &str, with_default_button: bool| {
        let mut setting = json!({
            "id": id,
            "label": "Default Encoder Function",
            "label_above": true,
            "span_label_stack": true,
            "element": "listbox",
            "value": "encoder_function",
            "choices": encoder_choices(mask.unwrap_or(u32::MAX)),
        });
        if with_default_button {
            setting["action_button"] = json!({
                "id": "default_device",
                "label": "Default",
                "element": "button",
                "value": "arc_default_device",
                "action": "arc_default",
            });
        }
        setting
    };
    // The PC encoder setting carries All Off and Default as a stack
    // of side buttons in the secondary stack (GUI-SPEC §16.11);
    // they are settings of their own for validation.
    let pc_buttons = json!([
        {
            "id": "all_off_pc", "label": "All Off", "element": "button",
            "value": "arc_all_off_pc", "action": "arc_all_off"
        },
        {
            "id": "default_pc", "label": "Default", "element": "button",
            "value": "arc_default_pc", "action": "arc_default"
        },
    ]);
    // No caption in front of the listbox: the section title above
    // it says it. The listbox starts in the first stack and spans
    // the first two stacks, as in the reference host dialog.
    let usage_setting = json!({
        "id": "usage",
        "label": "",
        "span_label_stack": true,
        "element": "listbox",
        "value": "usage",
        "choices": [
            { "value": "shared", "label": "Shared" },
            { "value": "ignore", "label": "Ignore PC connected ARC USB" },
            { "value": "offline", "label": "Disable when device is offline" },
        ],
    });
    let mut usage_setting = usage_setting;
    usage_setting["action_checkbox"] = json!({
        "id": "sys_ex_only",
        "label": "SysEx only",
        "element": "checkbox",
        "value": "sys_ex_only",
    });
    let import_export = vec![
        json!({
            "id": "arc_export", "label": "SAVE", "element": "button",
            "value": "arc_export", "action": "arc_export"
        }),
        json!({
            "id": "arc_import", "label": "LOAD", "element": "button",
            "value": "arc_import", "action": "arc_import"
        }),
    ];

    let mut remote_settings = remote_rows.to_vec();
    remote_settings.push(encoder_setting("encoder_function_device", true));
    let mut encoder_pc = encoder_setting("encoder_function_pc", false);
    encoder_pc["action_buttons"] = pc_buttons;
    let encoder_pc_settings = vec![encoder_pc];

    let menu = json!({
        "tabs": [
            {
                "id": "arc_device",
                "title": "ARC and Function Keys",
                "columns": [
                    { "sections": [
                        { "id": "remote_controller", "title": "Remote Controller",
                          "settings": remote_settings },
                        { "id": "function_keys", "title": "Function Keys",
                          "settings": function_rows.to_vec() },
                        { "id": "import_export",
                          "title": "Import/Export all ARC, Function Keys and ARC USB Settings",
                          "settings": import_export },
                    ] }
                ],
            },
            {
                "id": "arc_usb",
                "title": "ARC USB Settings",
                "columns": [
                    { "sections": [
                        { "id": "keys", "title": "Keys",
                          "settings": key_rows_pc.to_vec() },
                        { "id": "foot_switch", "title": "Foot Switch",
                          "settings": footswitch_rows.to_vec() },
                        // No section title: the setting's own label
                        // above its listbox already says it. A
                        // section header repeating the label is
                        // not shown (GUI-SPEC §16.11).
                        { "id": "encoder", "title": "",
                          "settings": encoder_pc_settings },
                        { "id": "usage", "title": "Usage of PC connected ARC USB",
                          "settings": [usage_setting] },
                    ] }
                ],
            },
        ]
    });

    let assignment_values = |defaults: &[KeyAssignment]| {
        let mut object = serde_json::Map::new();
        for (index, assignment) in defaults.iter().enumerate() {
            let code_str = assignment.code.to_string();
            let class = class_of_code(&code_str);
            object.insert(
                index.to_string(),
                json!({
                    "command": code_str,
                    "mode": mode_str(class, assignment.mode),
                }),
            );
        }
        Value::Object(object)
    };
    let defaults = json!({
        "encoder_function": "main_default",
        "usage": "shared",
        "sys_ex_only": false,
        "assignments_device": assignment_values(&device_defaults),
        "assignments_pc": assignment_values(&PC_DEFAULTS),
    });
    (menu, defaults)
}

/// Read one dotted value path (`a.0.command`) from a values object.
fn value_at<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = root;
    for segment in path.split('.') {
        current = current.get(segment)?;
    }
    Some(current)
}

fn choice_ok(choices: &Value, value: &str) -> bool {
    choices
        .as_array()
        .is_some_and(|list| {
            list.iter().any(|choice| {
                choice.get("value").and_then(Value::as_str) == Some(value)
                    && choice.get("unavailable").and_then(Value::as_bool) != Some(true)
            })
        })
}

/// Validate candidate page values against a menu definition.
/// Returns the ids of the invalid settings. A setting whose value
/// did not change from `current` is not refused for being disabled.
pub fn validate_menu_values(
    menu: &Value,
    candidate: &Value,
    current: Option<&Value>,
) -> Vec<String> {
    let mut invalid = Vec::new();
    let tabs = menu.get("tabs").and_then(Value::as_array);
    let Some(tabs) = tabs else {
        return invalid;
    };
    // Flatten settings with their sections for `requires` lookups.
    let mut settings: Vec<&Value> = Vec::new();
    for tab in tabs {
        collect_settings(tab, &mut settings);
    }
    let find_setting = |id: &str| {
        settings
            .iter()
            .find(|setting| setting.get("id").and_then(Value::as_str) == Some(id))
    };
    for setting in &settings {
        let id = setting
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let element = setting
            .get("element")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let disabled = setting.get("enabled").and_then(Value::as_bool) == Some(false)
            || setting.get("requires").and_then(Value::as_str).is_some_and(|req| {
                find_setting(req).is_some_and(|req_setting| {
                    req_setting
                        .get("value")
                        .and_then(Value::as_str)
                        .is_some_and(|path| {
                            value_at(candidate, path).and_then(Value::as_bool) == Some(false)
                        })
                })
            });
        let check = |path: &str, choices_key: &str, invalid: &mut Vec<String>| {
            let Some(value) = value_at(candidate, path) else {
                return;
            };
            let unchanged = current.is_some_and(|cur| value_at(cur, path) == Some(value));
            if disabled && !unchanged {
                invalid.push(id.clone());
                return;
            }
            if element == "label" || element == "progress" {
                if !unchanged {
                    invalid.push(id.clone());
                }
                return;
            }
            if !choices_key.is_empty() && !unchanged {
                let ok = value.as_str().is_some_and(|text| {
                    choice_ok(
                        setting.get(choices_key).unwrap_or(&Value::Null),
                        text,
                    )
                });
                if !ok {
                    invalid.push(id.clone());
                }
            }
        };
        match element {
            "checkbox" => {
                if let Some(path) = setting.get("value").and_then(Value::as_str) {
                    if let Some(value) = value_at(candidate, path) {
                        if !value.is_boolean() {
                            invalid.push(id.clone());
                        } else {
                            check(path, "", &mut invalid);
                        }
                    }
                }
            }
            "radio_group" | "listbox" => {
                if let Some(path) = setting.get("value").and_then(Value::as_str) {
                    check(path, "choices", &mut invalid);
                }
            }
            "button" => {
                if let Some(path) = setting.get("value").and_then(Value::as_str) {
                    if let Some(value) = value_at(candidate, path) {
                        if value.as_bool() != Some(true) {
                            invalid.push(id.clone());
                        }
                    }
                }
            }
            "assignment_row" => {
                for (path_key, choices_key) in [
                    ("command_value", "command_choices"),
                    ("mode_value", "mode_choices"),
                ] {
                    if let Some(path) = setting.get(path_key).and_then(Value::as_str) {
                        check(path, choices_key, &mut invalid);
                    }
                }
            }
            "slider" => {
                if let Some(path) = setting.get("value").and_then(Value::as_str) {
                    if let Some(number) = value_at(candidate, path).and_then(Value::as_f64) {
                        let min = setting.get("min").and_then(Value::as_f64).unwrap_or(f64::MIN);
                        let max = setting.get("max").and_then(Value::as_f64).unwrap_or(f64::MAX);
                        if !(min..=max).contains(&number) {
                            invalid.push(id.clone());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    invalid.dedup();
    invalid
}

fn collect_settings<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    if let Some(array) = node.as_array() {
        for item in array {
            collect_settings(item, out);
        }
        return;
    }
    if node.get("element").is_some() && node.get("id").is_some() {
        out.push(node);
        // A side control (action_button / action_checkbox /
        // action_buttons) is a setting of its own for validation,
        // with its own id.
        for side_key in ["action_button", "action_checkbox"] {
            if let Some(side) = node.get(side_key) {
                if side.get("element").is_some() && side.get("id").is_some() {
                    out.push(side);
                }
            }
        }
        if let Some(sides) = node.get("action_buttons").and_then(Value::as_array) {
            for side in sides {
                if side.get("element").is_some() && side.get("id").is_some() {
                    out.push(side);
                }
            }
        }
        return;
    }
    if let Some(object) = node.as_object() {
        for value in object.values() {
            collect_settings(value, out);
        }
    }
}

/// Parse stored ARC page values into an executor configuration.
/// Missing or unparsable rows fall back to the bank defaults.
/// Callers without a served unit keep the unconditional defaults.
pub fn arc_assignments_from_values(values: &Value) -> ProgramKeysConfig {
    arc_assignments_from_values_masked(values, None)
}

/// Parse stored ARC page values with the served unit's capability
/// mask applied to the fresh-defaults fallback.
/// Stored rows parse unchanged; only missing or unparsable rows
/// take the mask-aware defaults.
pub fn arc_assignments_from_values_masked(
    values: &Value,
    mask: Option<u32>,
) -> ProgramKeysConfig {
    let mut config = ProgramKeysConfig::default();
    let parse_rows = |key: &str, defaults: &[KeyAssignment]| -> Vec<KeyAssignment> {
        let stored = values.get(key);
        defaults
            .iter()
            .enumerate()
            .map(|(index, fallback)| {
                let Some(row) = stored.and_then(|rows| rows.get(index.to_string())) else {
                    return *fallback;
                };
                let Some(code) = row
                    .get("command")
                    .and_then(Value::as_str)
                    .and_then(|text| text.parse::<i16>().ok())
                else {
                    return *fallback;
                };
                let class = class_of_code(&code.to_string());
                let byte = row
                    .get("mode")
                    .and_then(Value::as_str)
                    .and_then(|text| mode_byte(class, text))
                    .unwrap_or(fallback.mode);
                let mode = gated_mode_byte(class, byte);
                KeyAssignment { code, mode }
            })
            .collect()
    };
    let device_defaults: Vec<KeyAssignment> = device_defaults_for_mask(mask);
    config.device = parse_rows("assignments_device", &device_defaults);
    config.pc = parse_rows("assignments_pc", &PC_DEFAULTS);
    if let Some(slot) = values.get("encoder_function").and_then(Value::as_str) {
        config.encoder_function = slot.to_string();
    }
    if let Some(usage) = values.get("usage").and_then(Value::as_str) {
        config.usage = usage.to_string();
    }
    if let Some(sys_ex_only) = values.get("sys_ex_only").and_then(Value::as_bool) {
        config.sys_ex_only = sys_ex_only;
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::profile;

    #[test]
    fn ucx_mask_and_gating_match_the_reference_host() {
        assert_eq!(
            arc_command_mask(ProfileId::UcxIf5, 0xff),
            0x81000,
            "UCX product 6 mask with generation bit"
        );
        let (menu, _defaults) = arc_menu(profile(ProfileId::UcxIf5), 0xff);
        let first_row = menu["tabs"][0]["columns"][0]["sections"][0]["settings"][0].clone();
        let choices = first_row["command_choices"].as_array().unwrap();
        // The offered list is the gated list minus the commands the
        // executor cannot run. Row 0's default is executable, so no
        // unavailable choice is offered there.
        assert!(
            choices
                .iter()
                .all(|choice| choice.get("unavailable").is_none()),
            "no unavailable choice leaks into a row list"
        );
        let labels: Vec<&str> = choices
            .iter()
            .filter_map(|choice| choice.get("label").and_then(Value::as_str))
            .collect();
        assert!(labels.contains(&"Speaker B Select"));
        assert!(!labels.contains(&"Mute Phones 1"));
        assert!(!labels.contains(&"Undo"));
        assert!(!labels.contains(&"Global Mute"));
        assert!(!labels.contains(&"Record Start"));
        assert!(!labels.contains(&"Instrument 2"));
    }

    #[test]
    fn encoder_choices_gate_phones_by_profile() {
        let (menu, _defaults) = arc_menu(profile(ProfileId::UcxIf5), 0xff);
        // Remote Controller section: Prog, A-F, then the encoder
        // setting last, its label above its listbox.
        let encoder = &menu["tabs"][0]["columns"][0]["sections"][0]["settings"][7];
        let labels: Vec<&str> = encoder["choices"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|choice| choice.get("label").and_then(Value::as_str))
            .collect();
        assert_eq!(labels.len(), 9);
        assert_eq!(labels[0], "Volume Main (Default)");
        assert_eq!(labels[8], "Volume Main (TotalControl)");
        assert_eq!(encoder["label"], "Default Encoder Function");
        assert_eq!(encoder["label_above"], json!(true));
        assert_eq!(encoder["action_button"]["value"], "arc_default_device");
        assert_eq!(encoder["action_button"]["label"], "Default");
    }

    #[test]
    fn tmfx_faithful_layout_and_mode_lists() {
        let (menu, _defaults) = arc_menu(profile(ProfileId::UcxIf5), 0xff);
        let tab = |index: usize| &menu["tabs"][index];
        // Both tabs are one column, as in the reference dialogs.
        assert_eq!(tab(0)["columns"].as_array().unwrap().len(), 1);
        assert_eq!(tab(1)["columns"].as_array().unwrap().len(), 1);
        let sections = |index: usize| tab(index)["columns"][0]["sections"].as_array().unwrap();
        let device_sections = sections(0);
        assert_eq!(device_sections[0]["id"], "remote_controller");
        assert_eq!(device_sections[0]["title"], "Remote Controller");
        assert_eq!(device_sections[1]["id"], "function_keys");
        assert_eq!(device_sections[1]["title"], "Function Keys");
        assert_eq!(device_sections[2]["id"], "import_export");
        assert_eq!(
            device_sections[2]["title"],
            "Import/Export all ARC, Function Keys and ARC USB Settings"
        );
        let io_values: Vec<&str> = device_sections[2]["settings"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["value"].as_str())
            .collect();
        assert_eq!(io_values, ["arc_export", "arc_import"]);
        let pc_sections = sections(1);
        assert_eq!(pc_sections[0]["title"], "Keys");
        assert_eq!(pc_sections[1]["title"], "Foot Switch");
        assert_eq!(pc_sections[1]["settings"][0]["label"], "fs");
        // No section title repeating the encoder setting's label:
        // the setting carries "Default Encoder Function" above its
        // listbox, and All Off / Default ride beside it as a stack
        // of side buttons, not as rows of their own.
        assert_eq!(pc_sections[2]["title"], "");
        let pc_encoder = &pc_sections[2]["settings"][0];
        assert_eq!(pc_sections[2]["settings"].as_array().unwrap().len(), 1);
        assert_eq!(pc_encoder["label"], "Default Encoder Function");
        assert_eq!(pc_encoder["label_above"], json!(true));
        // The encoder listbox starts in the first stack and spans
        // the first two stacks, as in the reference host dialog.
        assert_eq!(pc_encoder["span_label_stack"], json!(true));
        let side_buttons: Vec<&str> = pc_encoder["action_buttons"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|b| b["value"].as_str())
            .collect();
        assert_eq!(side_buttons, ["arc_all_off_pc", "arc_default_pc"]);
        assert_eq!(pc_sections[3]["title"], "Usage of PC connected ARC USB");
        assert_eq!(pc_sections[0]["settings"][0]["label"], "1");
        assert_eq!(pc_sections[0]["settings"][14]["label"], "15");
        // The usage listbox carries no caption in front of it; the
        // section title above it says it. It starts in the first
        // stack and spans the first two stacks. SysEx only sits
        // beside it as a writable checkbox.
        let usage = &pc_sections[3]["settings"][0];
        assert_eq!(usage["label"], "");
        assert_eq!(usage["span_label_stack"], json!(true));
        assert_eq!(usage["action_checkbox"]["value"], "sys_ex_only");
        assert_eq!(usage["action_checkbox"]["element"], "checkbox");
        assert!(usage["action_checkbox"].get("enabled").is_none());

        let mode_values = |setting: &Value| -> Vec<String> {
            setting["mode_choices"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|c| c["value"].as_str().map(str::to_string))
                .collect()
        };
        // Device Prog (class 0, UCX kind 0): six modes, no Push-off
        // or-on. PC Speaker B row (class 0): all seven, the seventh
        // labelled "Push-off on-or".
        let prog = &device_sections[0]["settings"][0];
        assert_eq!(mode_values(prog).len(), 6);
        assert!(!mode_values(prog).iter().any(|m| m == "push_off_or"));
        let pc_speaker_b = &pc_sections[0]["settings"][13];
        let pc_modes = mode_values(pc_speaker_b);
        assert_eq!(pc_modes.len(), 7);
        assert_eq!(pc_modes[6], "push_off_or");
        let pc_labels: Vec<&str> = pc_speaker_b["mode_choices"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["label"].as_str())
            .collect();
        assert_eq!(pc_labels[6], "Push-off on-or");
        // Babyface classic (product 5): device Prog offers Toggle only.
        let (bf_menu, _bf_defaults) = arc_menu(profile(ProfileId::BabyfaceClassic), 0xff);
        let bf_prog = &bf_menu["tabs"][0]["columns"][0]["sections"][0]["settings"][0];
        assert_eq!(mode_values(bf_prog), ["toggle"]);
    }

    #[test]
    fn defaults_validate_and_parse_back() {
        let (menu, defaults) = arc_menu(profile(ProfileId::UcxIf5), 0xff);
        assert!(
            validate_menu_values(&menu, &defaults, Some(&defaults)).is_empty(),
            "defaults must validate against themselves"
        );
        let config = arc_assignments_from_values(&defaults);
        assert_eq!(config, ProgramKeysConfig::default());
    }

    #[test]
    fn ungated_menu_validates_and_offers_every_command() {
        let (menu, defaults) = arc_menu_ungated();
        assert!(
            validate_menu_values(&menu, &defaults, Some(&defaults)).is_empty(),
            "offline defaults must validate against the ungated menu"
        );
        // Executable commands from every product appear offline.
        let text = menu.to_string();
        assert!(text.contains("Speaker B"), "ungated menu offers the superset");
        assert_eq!(arc_assignments_from_values(&defaults), ProgramKeysConfig::default());
    }

    #[test]
    fn stored_mode_byte_is_gated_by_command_class() {
        // Class 1 (Cue Phones 1, code -10) and class 2 (code -20)
        // store toggle mode for any stored mode string.
        assert_eq!(mode_byte(1, "push"), Some(0));
        assert_eq!(mode_byte(2, "push_or"), Some(0));
        // Class 3 keeps only the enable byte.
        assert_eq!(mode_byte(3, "push_enc"), Some(MODE_ENABLE));
        assert_eq!(mode_byte(3, "enable"), Some(MODE_ENABLE));
        assert_eq!(mode_byte(3, "push"), Some(0));
        assert_eq!(mode_byte(3, "disable"), Some(0));
        // Class 0 stores the byte verbatim.
        assert_eq!(mode_byte(0, "push"), Some(MODE_PUSH));
        assert_eq!(mode_byte(0, "push_or"), Some(4));
        // The gate also covers the fallback byte of a row whose
        // stored mode string is unparsable.
        let values = json!({
            "assignments_device": {
                "0": { "command": "-10", "mode": "push" },
                "1": { "command": "-89", "mode": "push" },
                "2": { "command": "-89", "mode": "push_enc" },
                "3": { "command": "-10" },
            }
        });
        let config = arc_assignments_from_values(&values);
        assert_eq!(config.device[0].mode, 0);
        assert_eq!(config.device[1].mode, 0);
        assert_eq!(config.device[2].mode, MODE_ENABLE);
        assert_eq!(config.device[3].mode, 0);
    }

    #[test]
    fn fresh_device_defaults_follow_the_capability_mask() {
        let unconditional = device_defaults_for_mask(None);
        assert_eq!(unconditional, ProgramKeysConfig::default().device);
        // A mask carrying 0x2000000 replaces rows 0 to 6 with the
        // sentinel assignment. Extra rows keep their defaults.
        let sentinel = device_defaults_for_mask(Some(0x200_0000));
        for row in sentinel.iter().take(7) {
            assert_eq!(
                *row,
                KeyAssignment {
                    code: -1,
                    mode: MODE_TOGGLE
                }
            );
        }
        assert_eq!(sentinel[7], unconditional[7]);
        // A mask carrying 0x20000 takes the same sentinel arm.
        let sentinel = device_defaults_for_mask(Some(0x2_0000));
        assert_eq!(sentinel[0].code, -1);
        // A mask with none of 0x40000, 0x80000, 0x200000, or
        // 0x800000 forces row 1 to toggle mode and rows 0, 5 and 6
        // to the no-function command, with no sentinel.
        let row1 = device_defaults_for_mask(Some(0x400_0000));
        assert_eq!(row1[0].code, -1);
        assert_eq!(row1[0].mode, unconditional[0].mode);
        assert_eq!(row1[1].code, unconditional[1].code);
        assert_eq!(row1[1].mode, MODE_TOGGLE);
        assert_eq!(row1[5].code, -1);
        assert_eq!(row1[6].code, -1);
        let row1 = device_defaults_for_mask(Some(0x10_0000));
        assert_eq!(row1[0].code, -1);
        assert_eq!(row1[5].code, -1);
        assert_eq!(row1[6].code, -1);
        assert_eq!(row1[1].mode, MODE_TOGGLE);
        // The UCX mask (product 6) takes neither arm.
        assert_eq!(
            device_defaults_for_mask(Some(0x81000)),
            unconditional
        );
        // Current-generation product 8 (0x200000 with the
        // generation bit 0x1000) seeds rows 0 to 6 in toggle
        // mode; their codes keep their defaults.
        let current = device_defaults_for_mask(Some(0x20_1000));
        for (row, base) in current.iter().take(7).zip(unconditional.iter()) {
            assert_eq!(row.mode, MODE_TOGGLE);
            assert_eq!(row.code, base.code);
        }
        assert_eq!(current[7], unconditional[7]);
        // Product 8 below that generation keeps the
        // unconditional defaults.
        assert_eq!(
            device_defaults_for_mask(Some(0x20_0000)),
            unconditional
        );
        // Missing stored rows fall back to the mask-aware defaults.
        let config =
            arc_assignments_from_values_masked(&json!({}), Some(0x200_0000));
        assert_eq!(config.device[0].code, -1);
        assert_eq!(config.device[7], unconditional[7]);
        // Stored rows parse unchanged under a mask.
        let (_, defaults) = arc_menu_ungated();
        let config = arc_assignments_from_values_masked(&defaults, Some(0x200_0000));
        assert_eq!(config, ProgramKeysConfig::default());
    }

    #[test]
    fn validation_refuses_bad_unavailable_and_disabled_values() {
        let (menu, defaults) = arc_menu(profile(ProfileId::UcxIf5), 0xff);
        let mut bad = defaults.clone();
        bad["assignments_device"]["0"]["command"] = json!("999");
        assert!(!validate_menu_values(&menu, &bad, Some(&defaults)).is_empty());

        let mut unavailable = defaults.clone();
        // Global Mute (code 1) is on the UCX gated list but the
        // executor cannot run it: not offered, writes refused.
        unavailable["assignments_device"]["0"]["command"] = json!("1");
        assert!(
            menu["tabs"][0]["columns"][0]["sections"][0]["settings"][0]["command_choices"]
                .as_array()
                .unwrap()
                .iter()
                .all(|choice| choice["value"] != "1"),
            "unavailable commands are not offered"
        );
        assert!(!validate_menu_values(&menu, &unavailable, Some(&defaults)).is_empty());
        // Snapshot 1 on F4 is an available assignment (the bank
        // defaults are snapshots): offered without the mark.
        let f4 = &menu["tabs"][0]["columns"][0]["sections"][1]["settings"][0];
        assert_eq!(f4["label"], "F4");
        assert!(f4["command_choices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|choice| choice["value"] == "-20"
                && choice.get("unavailable").is_none()));

        let mut sysex = defaults.clone();
        sysex["sys_ex_only"] = json!(true);
        let invalid = validate_menu_values(&menu, &sysex, Some(&defaults));
        assert!(
            !invalid.iter().any(|id| id == "sys_ex_only"),
            "sys_ex_only is a writable checkbox"
        );
        let mut stored = defaults.clone();
        stored["sys_ex_only"] = json!(true);
        assert!(arc_assignments_from_values(&stored).sys_ex_only);
    }
}
