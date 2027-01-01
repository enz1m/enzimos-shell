use enzimos_shell::{bus, commands::Command};
use tokio::sync::Mutex;

pub(super) async fn change(command: Command) -> Option<u8> {
    // Repeated keys must read the result of the preceding write.
    static SERIAL: Mutex<()> = Mutex::const_new(());
    bus::bounded(async {
        let _guard = SERIAL.lock().await;
        let system = bus::system().await?;
        let light = zbus::Proxy::new(
            &system,
            "org.freedesktop.UPower",
            "/org/freedesktop/UPower/KbdBacklight",
            "org.freedesktop.UPower.KbdBacklight",
        )
        .await
        .ok()?;
        let max: i32 = light.call("GetMaxBrightness", &()).await.ok()?;
        if max <= 0 {
            return None;
        }
        let current: i32 = light.call("GetBrightness", &()).await.ok()?;
        let next = next_level(command, current, max)?;
        if next != current {
            light
                .call::<_, _, ()>("SetBrightness", &(next,))
                .await
                .ok()?;
        }
        Some(((i64::from(next) * 100 + i64::from(max) / 2) / i64::from(max)) as u8)
    })
    .await
    .flatten()
}

fn next_level(command: Command, current: i32, max: i32) -> Option<i32> {
    if !(0..=max).contains(&current) {
        return None;
    }
    let step = (max / 20).max(1);
    Some(match command {
        Command::KeyboardLightUp => current.saturating_add(step).min(max),
        Command::KeyboardLightDown => (current - step).max(0),
        Command::KeyboardLightToggle if current == max => 0,
        Command::KeyboardLightToggle if max <= 3 => current + 1,
        Command::KeyboardLightToggle if current < max / 2 => max / 2,
        Command::KeyboardLightToggle => max,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_levels_follow_the_hardware_range() {
        for (max, cycle) in [
            (1, &[1, 0][..]),
            (2, &[1, 2, 0]),
            (3, &[1, 2, 3, 0]),
            (100, &[50, 100, 0]),
        ] {
            let mut level = 0;
            for expected in cycle {
                level = next_level(Command::KeyboardLightToggle, level, max).unwrap();
                assert_eq!(level, *expected);
            }
            assert_eq!(next_level(Command::KeyboardLightUp, max, max), Some(max));
            assert_eq!(next_level(Command::KeyboardLightDown, 0, max), Some(0));
        }
    }
}
