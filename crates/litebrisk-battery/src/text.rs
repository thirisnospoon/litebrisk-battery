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
pub(crate) const HELD: &str = "The charger is holding the battery. This is the battery's \
     own small drain, not what the laptop uses.";
pub(crate) const NOT_ESTIMATED: &str = "Not estimated yet";
pub(crate) const NO_FORECAST: &str = "A forecast needs some time on battery power. The \
     readings it uses are being kept from now on.";

pub(crate) const HEALTH_ROW: &str = "Health";
pub(crate) const DESIGN: &str = "Design capacity";
pub(crate) const FULL_CHARGE: &str = "Full-charge capacity";
pub(crate) const CYCLES: &str = "Charge cycles";
pub(crate) const CHEMISTRY: &str = "Chemistry";
pub(crate) const MANUFACTURER: &str = "Manufacturer";
pub(crate) const ABOVE_DESIGN: &str = "Holds a little more than it was designed to. \
     Batteries measure their capacity within a few percent, so this means no measurable \
     wear.";
pub(crate) const HEALTH_RELATIVE: &str = "The battery reports relative units, so its health \
     cannot be worked out.";
pub(crate) const HEALTH_MISSING: &str = "The battery does not report its design or \
     full-charge capacity, or reports values that do not fit together.";

pub(crate) const HISTORY_EMPTY: &str = "Charge and discharge sessions, energy use and sleep \
     will be shown here, from the readings kept from now on.";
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
