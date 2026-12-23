//! Programs start with the variables of this process. Explorer takes over what
//! an installer or the user changes; the launcher, running since login, has to
//! do so too, or a terminal opened from it does not know a new PATH.

use std::collections::BTreeMap;
#[cfg(target_os = "windows")]
use std::sync::Mutex;

/// UTF-16, as Windows has them.
type Variables = BTreeMap<Vec<u16>, Vec<u16>>;

/// What the user's variables were when last looked at. This process can have
/// others besides, from the program that started it.
#[cfg(target_os = "windows")]
static KNOWN: Mutex<Option<Variables>> = Mutex::new(None);

/// Brings this process up to date with the user's variables. The first call
/// only remembers them.
#[cfg(target_os = "windows")]
pub fn follow() {
    use windows::{core::PCWSTR, Win32::System::Environment::SetEnvironmentVariableW};

    let now = match users_variables() {
        Ok(now) => now,
        Err(e) => {
            eprintln!("[FromZero] Environment not read: {e}");
            return;
        }
    };
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    for (name, value) in known.iter().flat_map(|known| changes(known, &now)) {
        let zero_ended = |text: &[u16]| [text, &[0]].concat();
        let name = zero_ended(name);
        let value = value.map(zero_ended);
        let value = value
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));
        // SAFETY: both end with a zero and outlive the call.
        let _ = unsafe { SetEnvironmentVariableW(PCWSTR(name.as_ptr()), value) };
    }
    *known = Some(now);
}

/// The variables a program gets that the user starts now.
#[cfg(target_os = "windows")]
fn users_variables() -> windows::core::Result<Variables> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
    use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token = HANDLE::default();
    let mut block = std::ptr::null_mut();
    // SAFETY: the token and the block are released once, after their last use.
    // The block ends with an empty string, where `parse` stops.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_DUPLICATE,
            &mut token,
        )?;
        let made = CreateEnvironmentBlock(&mut block, Some(token), false);
        let _ = CloseHandle(token);
        made?;
        let mut next = block.cast::<u16>().cast_const();
        let variables = parse(std::iter::from_fn(|| {
            let unit = *next;
            next = next.add(1);
            Some(unit)
        }));
        let _ = DestroyEnvironmentBlock(block);
        Ok(variables)
    }
}

/// Reads "NAME=value" strings, each ended by a zero, up to an empty one, and
/// nothing behind that.
fn parse(mut units: impl Iterator<Item = u16>) -> Variables {
    let mut variables = Variables::new();
    loop {
        let entry: Vec<u16> = units.by_ref().take_while(|&unit| unit != 0).collect();
        if entry.is_empty() {
            return variables;
        }
        if let Some(at) = entry.iter().position(|&unit| unit == u16::from(b'=')) {
            // "=C:" and the like are not the user's.
            if at > 0 {
                variables.insert(entry[..at].to_vec(), entry[at + 1..].to_vec());
            }
        }
    }
}

/// The variables that are new, have another value or, as None, are gone.
fn changes<'a>(
    before: &'a Variables,
    now: &'a Variables,
) -> impl Iterator<Item = (&'a [u16], Option<&'a [u16]>)> {
    let gone = before.keys().filter(|name| !now.contains_key(*name));
    let set = now
        .iter()
        .filter(|(name, value)| before.get(*name) != Some(*value));
    gone.map(|name| (name.as_slice(), None))
        .chain(set.map(|(name, value)| (name.as_slice(), Some(value.as_slice()))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variables(text: &str) -> Variables {
        // What lies behind the end is not looked at.
        let mut units = format!("{text}\0").encode_utf16().collect::<Vec<_>>();
        units.push(0);
        let mut units = units.into_iter();
        let found = parse(std::iter::from_fn(|| {
            Some(units.next().expect("read past the end"))
        }));
        assert!(!text.is_empty() || found.is_empty());
        found
    }

    #[test]
    fn only_what_changed_is_taken_over() {
        let before = variables("=C:=C:\\\0PATH=a;b\0TEMP=t\0OLD=1");
        assert_eq!(before.len(), 3);
        let now = variables("NEW=x=y\0PATH=a;b;c\0TEMP=t");
        let text = String::from_utf16_lossy;
        let changed: Vec<_> = changes(&before, &now)
            .map(|(name, value)| (text(name), value.map(text)))
            .collect();
        let set = |name: &str, value: &str| (name.to_string(), Some(value.to_string()));
        assert_eq!(
            changed,
            [
                ("OLD".to_string(), None),
                set("NEW", "x=y"),
                set("PATH", "a;b;c")
            ]
        );
        assert_eq!(changes(&now, &now).count(), 0);
        assert!(variables("").is_empty());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_variable_the_user_sets_reaches_new_programs() {
        const NAME: &str = "FROMZERO_TEST_VARIABLE";
        let reg = |arguments: &[&str]| {
            let mut command = std::process::Command::new("reg");
            let done = command.args(arguments).output().unwrap();
            assert!(done.status.success(), "{done:?}");
        };
        follow();
        assert!(std::env::var(NAME).is_err());
        let key = "HKCU\\Environment";
        reg(&["add", key, "/v", NAME, "/d", "新 1", "/f"]);
        let started = std::time::Instant::now();
        follow();
        println!("environment read in {:?}", started.elapsed());
        let set = std::env::var(NAME);
        reg(&["delete", key, "/v", NAME, "/f"]);
        follow();
        assert_eq!(set.as_deref(), Ok("新 1"));
        assert!(std::env::var(NAME).is_err());
    }
}
