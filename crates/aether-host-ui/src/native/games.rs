use super::*;
use crate::importer;
use aether_emulator_bridge::profiles;
use aether_proto::profile::{Profile, valid_package};
use std::io::Read;

fn selected(state: &View) -> Option<&str> {
    state.package.as_deref()
}

fn choose_profile(hwnd: HWND, state: &mut View) -> io::Result<()> {
    let names = profiles::list()?;
    let mut labels = vec![
        "Phone controls only".to_owned(),
        "New game profile…".into(),
        "Free Fire  ·  com.dts.freefireth".into(),
    ];
    labels.extend(names.iter().map(|s| format!("Saved  ·  {s}")));
    let checked = match selected(state) {
        None => Some(0),
        Some(p) => names.iter().position(|s| s == p).map(|v| v + 3),
    };
    let Some(index) = choices(hwnd, PROFILE_MENU, &labels, checked) else {
        return Ok(());
    };
    let package = match index {
        0 => None,
        1 => return edit(hwnd, state, Profile::new(""), false),
        2 => Some("com.dts.freefireth".to_owned()),
        _ => Some(names[index - 3].clone()),
    };
    if state
        .app
        .as_ref()
        .is_some_and(|s| Some(&s.package) != package.as_ref())
    {
        state.app = None;
        state.guest = false;
    }
    state.package = package;
    state.status.clear();
    Ok(())
}

fn edit(hwnd: HWND, state: &mut View, initial: Profile, imported: bool) -> io::Result<()> {
    let before = initial.package.clone();
    let previous = if before.is_empty() {
        None
    } else {
        profiles::load(&before)?
    };
    let mut draft = if !imported {
        previous.clone().unwrap_or(initial)
    } else {
        initial
    };
    if let Some(profile) = &previous {
        draft.revision = profile.revision;
    }
    let Some(mut draft) = editor::edit(hwnd, draft)? else {
        return Ok(());
    };
    let existing = if draft.package == before {
        previous
    } else {
        profiles::load(&draft.package)?
    };
    let saved = if let Some(current) = existing {
        if (imported || draft.package != before)
            && !ask(
                hwnd,
                &format!(
                    "Replace the saved controls for {}?\n\nThe next revision will sync to a paired handheld playing this game.",
                    draft.package
                ),
            )
        {
            return Ok(());
        }
        draft.revision = current.revision;
        profiles::save(&draft)?
    } else {
        profiles::create(&draft)?
    };
    if state
        .app
        .as_ref()
        .is_some_and(|s| s.package != saved.package)
    {
        state.app = None;
        state.guest = false;
    }
    state.status = if state.terminal.is_some() {
        format!(
            "Saved revision {}. Check the terminal for confirmation.",
            saved.revision
        )
    } else {
        format!(
            "Saved revision {}. Pair to sync with your handheld.",
            saved.revision
        )
    };
    state.package = Some(saved.package);
    Ok(())
}

fn import(hwnd: HWND, state: &mut View) -> io::Result<()> {
    let Some(path) = pick(hwnd, "cfg")? else {
        return Ok(());
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(importer::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let package = selected(state).unwrap_or_default();
    let mut schemes = importer::parse(&bytes, package)?;
    let labels: Vec<_> = schemes
        .iter()
        .map(|s| {
            format!(
                "{}  ·  {} targets  ·  {} skipped",
                title_safe(&s.name).replace('&', "&&"),
                s.profile.bindings.iter().flatten().count(),
                s.skipped
            )
        })
        .collect();
    let Some(i) = choices(hwnd, IMPORT, &labels, None) else {
        return Ok(());
    };
    let scheme = schemes.swap_remove(i);
    if !ask(
        hwnd,
        &format!(
            "Review {}?\n\n{} tap or movement targets mapped. {} controls skipped. PC keys are labels for touch targets. Macros, repeats and mouse aiming are not executed. Verify the in-game positions before saving.",
            title_safe(&scheme.name),
            scheme.profile.bindings.iter().flatten().count(),
            scheme.skipped
        ),
    ) {
        return Ok(());
    }
    edit(hwnd, state, scheme.profile, true)
}

pub(super) fn action(hwnd: HWND, id: u32, state: &mut View) -> io::Result<()> {
    match id {
        APPS => {
            if let Some(app) = library::open(hwnd, state.app.as_ref())? {
                state.package = Some(app.package.clone());
                state.app = Some(app);
                state.guest = false;
                state.refresh()?;
                state.status =
                    "Select the matching emulator window and verify its controls.".into();
            }
        }
        PROFILE_MENU => choose_profile(hwnd, state)?,
        EDIT => edit(
            hwnd,
            state,
            Profile::new(selected(state).unwrap_or_default()),
            false,
        )?,
        IMPORT => import(hwnd, state)?,
        INPUT => {
            if let Some(index) = choices(
                hwnd,
                INPUT,
                &[
                    "Windows foreground touch".into(),
                    "In-guest touch through ADB".into(),
                ],
                Some(usize::from(state.guest)),
            ) {
                state.guest = index == 1;
            }
        }
        _ => return Err(err("Unknown game action.")),
    }
    Ok(())
}

pub(super) fn prepare(state: &View, args: &mut String) -> io::Result<String> {
    let Some(p) = selected(state) else {
        return Ok("Phone controls only".into());
    };
    if !valid_package(p) {
        return Err(err("Choose a valid Android package."));
    }
    let summary = if let Some(profile) = profiles::load(p)? {
        format!("{p}  ·  PC controls, revision {}", profile.revision)
    } else {
        format!("{p}  ·  Direct touch until a PC profile is saved")
    };
    if state.guest {
        let app = state
            .app
            .as_ref()
            .ok_or_else(|| err("Select an app through Android apps."))?;
        if app.package != p || state.target().is_none_or(|t| t.kind == "Windows") {
            return Err(err("Choose the matching emulator window for guest input."));
        }
        let dex = std::env::current_exe()?.with_file_name("aether-touch-daemon.dex");
        if !dex.is_file() {
            return Err(err("The guest touch DEX is missing."));
        }
        for value in [app.adb.to_str(), Some(&app.serial), dex.to_str()] {
            let s = value
                .filter(|s| {
                    !s.ends_with('\\') && !s.contains('"') && !s.chars().any(char::is_control)
                })
                .ok_or_else(|| err("Invalid emulator path."))?;
            args.push_str(&format!(" \"{s}\""));
        }
    }
    args.push_str(&format!(" --profile {p}"));
    let route = match &state.app {
        Some(a) if state.guest => format!(
            "Install the session touch helper and send guest input to {}. Verify the selected window belongs to this exact emulator.",
            a.serial
        ),
        Some(a) => format!(
            "Use foreground Windows touch. Verify this window shows {} on {}.",
            p, a.serial
        ),
        None => "Use foreground Windows touch. Confirm this window shows the chosen game.".into(),
    };
    Ok(format!(
        "{summary}\n{route}\nSaved revisions sync automatically during this session."
    ))
}
