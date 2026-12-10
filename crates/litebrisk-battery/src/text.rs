//! Every sentence the window shows, in one place, so the wording is reviewed together and a
//! translation later starts here.

pub(crate) const APP: &str = "Litebrisk Battery";

pub(crate) const OVERVIEW: &str = "Overview";
pub(crate) const HEALTH: &str = "Health";
pub(crate) const HISTORY: &str = "History";
pub(crate) const PROFILES: &str = "Profiles";
pub(crate) const DIAGNOSTICS: &str = "Diagnostics";

pub(crate) const READING: &str = "Reading the battery";
pub(crate) const NO_BATTERY: &str = "No battery found";
pub(crate) const NO_BATTERY_HINT: &str = "Windows reports no battery on this computer. If the \
     laptop has one, check that it is seated and that Device Manager lists it under \
     Batteries.";
pub(crate) const READ_FAILED: &str = "The battery could not be read";
pub(crate) const START_FAILED: &str = "Battery readings could not start";
pub(crate) const RETRY_HINT: &str = "Readings resume on their own once the battery answers \
     again. If this stays, restart the computer.";

pub(crate) const CHARGING: &str = "Charging";
pub(crate) const ON_BATTERY: &str = "On battery";
pub(crate) const PLUGGED: &str = "Plugged in, not charging";
pub(crate) const FULL: &str = "Fully charged";
pub(crate) const STATE_UNKNOWN: &str = "State unknown";

pub(crate) const ENERGY: &str = "Energy";
pub(crate) const POWER: &str = "Power";
pub(crate) const SOURCE: &str = "Power source";
pub(crate) const SAVER: &str = "Battery saver";
pub(crate) const RUNTIME: &str = "Time remaining";
pub(crate) const UNKNOWN: &str = "Unknown";
pub(crate) const NOT_REPORTED: &str = "Not reported";
pub(crate) const AC: &str = "AC adapter";
pub(crate) const BATTERY: &str = "Battery";
pub(crate) const ON: &str = "On";
pub(crate) const OFF: &str = "Off";
/// How a draw or charge rate reads, by the way energy flows.
pub(crate) fn from_battery(watts: &str) -> String {
    format!("{watts} from the battery")
}

pub(crate) fn into_battery(watts: &str) -> String {
    format!("{watts} into the battery")
}

pub(crate) fn wear(percent: &str) -> String {
    format!("Wear: {percent} of the design capacity is lost.")
}

pub(crate) fn of(part: &str, whole: &str) -> String {
    format!("{part} of {whole}")
}

pub(crate) const RELATIVE: &str = "The battery reports relative units, so energy in Wh is \
     unknown.";
pub(crate) const NOT_ESTIMATED: &str = "Not estimated yet";

pub(crate) const HEALTH_ROW: &str = "Health";
pub(crate) const DESIGN: &str = "Design capacity";
pub(crate) const FULL_CHARGE: &str = "Full-charge capacity";
pub(crate) const CYCLES: &str = "Charge cycles";
pub(crate) const CHEMISTRY: &str = "Chemistry";
pub(crate) const MANUFACTURER: &str = "Manufacturer";
pub(crate) const HEALTH_RELATIVE: &str = "The battery reports relative units, so its health \
     cannot be worked out.";
pub(crate) const HEALTH_MISSING: &str = "The battery does not report its design or \
     full-charge capacity, or reports values that do not fit together.";

pub(crate) const APPS: &str = "Programs on battery";
pub(crate) const APPS_EMPTY: &str = "Nothing recorded yet. Programs are measured once a minute \
     while the laptop runs on battery.";
pub(crate) const APPS_WINDOWS: &str = "Open Windows battery usage";
pub(crate) const DAY: &str = "24 hours";
pub(crate) const WEEK: &str = "7 days";
pub(crate) const MONTH: &str = "30 days";
pub(crate) const SYSTEM_PROGRAMS: &str = "System and services";
pub(crate) const OTHER_PROGRAMS: &str = "Other programs";
pub(crate) const BUSY_NOW: &str = "Busy now";
pub(crate) const BUSY_HINT: &str = "On battery that shortens the time left.";
pub(crate) const DONT_NOTIFY: &str = "Don't notify";
pub(crate) const NOTIFY_AGAIN: &str = "Notify again";
pub(crate) const TRAY_OPEN: &str = "Open";
pub(crate) const POWER_SECTION: &str = "Power mode and battery saver";
pub(crate) const PLUGGED_IN: &str = "Plugged in";
pub(crate) const NOW: &str = "Now";
pub(crate) const LENOVO_MODE: &str = "Lenovo mode";
pub(crate) const LAST_DAY: &str = "Last 24 hours";
pub(crate) const PLUGGED_IN_LEGEND: &str = "Plugged in";
pub(crate) const CHART_EMPTY: &str = "The chart fills in as readings are kept.";
pub(crate) const CHART_START: &str = "24 h ago";
pub(crate) const CHART_MIDDLE: &str = "12 h ago";
pub(crate) const CHART_END: &str = "Now";
pub(crate) const MODE_READ_ONLY: &str = "The power mode cannot be changed from here: the \
     active power plan has no power mode, or this version of Windows does not allow it.";
pub(crate) const OPEN_POWER_SETTINGS: &str = "Open power settings";
pub(crate) const UNDO: &str = "Undo";

pub(crate) fn power_mode(mode: platform::mode::PowerMode) -> &'static str {
    use platform::mode::PowerMode;
    match mode {
        PowerMode::Efficiency => "Best power efficiency",
        PowerMode::Balanced => "Balanced",
        PowerMode::Performance => "Best performance",
    }
}

pub(crate) fn mode_did_not_hold(
    asked: platform::mode::PowerMode,
    kept: Option<platform::mode::PowerMode>,
) -> String {
    match kept {
        Some(kept) => format!(
            "{} was not applied: Windows kept {}.",
            power_mode(asked),
            power_mode(kept)
        ),
        None => format!("{} was not applied.", power_mode(asked)),
    }
}

pub(crate) fn mode_changed_from(
    source: platform::mode::Source,
    previous: platform::mode::PowerMode,
) -> String {
    format!(
        "{}: changed from {}.",
        self::source(source),
        power_mode(previous)
    )
}

pub(crate) fn source(source: platform::mode::Source) -> &'static str {
    match source {
        platform::mode::Source::PluggedIn => PLUGGED_IN,
        platform::mode::Source::OnBattery => ON_BATTERY,
    }
}

pub(crate) fn lenovo_mode(mode: platform::lenovo::LenovoMode) -> &'static str {
    use platform::lenovo::LenovoMode;
    match mode {
        LenovoMode::IntelligentCooling => "Intelligent cooling",
        LenovoMode::BatterySaving => "Battery saving",
        LenovoMode::ExtremePerformance => "Extreme performance",
    }
}

pub(crate) fn lenovo_did_not_hold(asked: platform::lenovo::LenovoMode) -> String {
    format!("{} was not applied.", lenovo_mode(asked))
}

pub(crate) fn saver_did_not_hold(level: Option<u32>) -> String {
    match level {
        Some(level) => format!("Battery saver was not changed: Windows kept {level}%."),
        None => "Battery saver was not changed.".to_owned(),
    }
}
pub(crate) const SETTINGS: &str = "Settings";
pub(crate) const KEEP_IN_TRAY: &str = "Keep running in the notification area when closed";
pub(crate) const KEEP_IN_TRAY_NOTE: &str = "The battery is still watched and busy programs \
     are still reported. Exit in the icon's menu ends the app.";
pub(crate) const BUSY_NOTIFICATIONS: &str = "Tell me when a program keeps the laptop busy";
pub(crate) const BUSY_NOTIFICATIONS_NOTE: &str = "On battery, after 5 minutes of heavy use, \
     at most once every 3 hours for each program.";
pub(crate) const TRAY_EXIT: &str = "Exit";
pub(crate) const CHECK_UPDATES: &str = "Check for updates";
pub(crate) const CHECK_UPDATES_NOTE: &str = "Once a day, asks GitHub whether a newer version is \
     out. Nothing is downloaded until you click Download.";
pub(crate) const WHATS_NEW: &str = "What's new";
pub(crate) const LATER: &str = "Later";
pub(crate) const DOWNLOAD: &str = "Download";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const DISMISS: &str = "Dismiss";
pub(crate) const INSTALL_AND_RESTART: &str = "Install and restart";
pub(crate) const STARTING_SETUP: &str = "Starting the setup.";
pub(crate) const NOT_INSTALLED: &str = "This copy was not installed with the setup, so it \
     cannot update itself. The release page is open: download the setup or the zip there.";

pub(crate) fn update_available(version: update::Version) -> String {
    format!("Litebrisk Battery {version} is available.")
}

pub(crate) fn downloading(version: update::Version, got: &str, total: &str) -> String {
    format!("Downloading {version}: {got} of {total}.")
}

pub(crate) fn update_ready(version: update::Version) -> String {
    format!("Litebrisk Battery {version} is downloaded and checked.")
}

pub(crate) fn setup_did_not_start(error: &std::io::Error) -> String {
    format!("The setup did not start ({error}). Try again, or download it from the release page.")
}

pub(crate) fn busy_title(program: &str) -> String {
    format!("{program} is keeping the laptop busy")
}

/// The notification icon's tooltip: the charge and what the battery is doing.
pub(crate) fn tooltip(percent: Option<u32>, state: &str) -> String {
    match percent {
        Some(p) => format!("{APP}\n{p}%, {}", state.to_lowercase()),
        None => format!("{APP}\n{state}"),
    }
}
pub(crate) const APPS_NO_HISTORY: &str =
    "The history could not be opened, so programs are not recorded.";
pub(crate) const APPS_FAILED: &str = "The programs list could not be read";

/// The line above the list: how long the laptop ran on battery and what it used.
pub(crate) fn apps_summary(on_battery: &str, used: Option<&str>) -> String {
    match used {
        Some(used) => format!("{on_battery} on battery, {used} used."),
        None => format!("{on_battery} on battery."),
    }
}

/// How busy a program kept the computer on average.
pub(crate) fn cores(cores: f64) -> String {
    if cores < 0.05 {
        "under 0.1 cores".to_owned()
    } else {
        format!("{cores:.1} cores")
    }
}

pub(crate) fn gpu(share: f64) -> String {
    format!("GPU {:.0}%", share * 100.0)
}

/// A heavy program right now, for the list and the notification.
pub(crate) fn busy(program: &str, minutes: u32, cores: f64) -> String {
    format!(
        "{program} has kept {} busy for {minutes} minutes.",
        if cores >= 1.95 {
            format!("{cores:.0} processor cores")
        } else if cores >= 0.95 {
            "a processor core".to_owned()
        } else {
            "the graphics".to_owned()
        }
    )
}

pub(crate) const HISTORY_EMPTY: &str = "Charge and discharge sessions, energy use and sleep \
     will be shown here too, from the readings kept from now on.";
pub(crate) const PROFILES_EMPTY: &str = "Power settings that make the battery last longer \
     will be shown here, with what each changes and a way to undo it.";
pub(crate) const DIAGNOSTICS_EMPTY: &str = "Plain checks of the battery, the charger and \
     sleep will be shown here, with the Windows battery report on request.";
pub(crate) const NOT_YET: &str = "Not in this version yet";

pub(crate) const HISTORY_OFF: &str = "Readings are shown but not kept.";
pub(crate) const HISTORY_HELD: &str = "Readings are held in memory and written once saving \
     works again.";

pub(crate) const FOLDER_PROBLEM: &str = "Litebrisk Battery cannot open its data folder";
pub(crate) const FOLDER_HINT: &str = "Nothing was changed. Fix the problem above, for \
     example by connecting the drive that holds the folder, and start Litebrisk Battery \
     again.";
pub(crate) const RUNNING: &str = "Litebrisk Battery is already running";
pub(crate) const RUNNING_HINT: &str = "Switch to that window, or close it and start \
     Litebrisk Battery again.";
pub(crate) const CLOSE: &str = "Close";

/// What another copy holding the folder looks like to the user.
pub(crate) fn running(folder: &std::path::Path) -> String {
    format!(
        "Another window of Litebrisk Battery is using the data folder {}.",
        folder.display()
    )
}

/// The word for a chemistry code the driver reports; unknown codes are shown as they are.
pub(crate) fn chemistry(code: &str) -> &str {
    match code.to_ascii_uppercase().as_str() {
        "LION" | "LI-I" | "LI-ION" => "Lithium-ion",
        "LIP" | "LIPO" => "Lithium polymer",
        "NIMH" => "Nickel-metal hydride",
        "NICD" => "Nickel-cadmium",
        "PBAC" => "Lead-acid",
        _ => code,
    }
}

#[cfg(test)]
mod tests {
    use super::chemistry;

    #[test]
    fn chemistry_codes_become_words() {
        assert_eq!(chemistry("LION"), "Lithium-ion");
        assert_eq!(chemistry("LiP"), "Lithium polymer");
        assert_eq!(chemistry("Zn-air"), "Zn-air");
    }
}
