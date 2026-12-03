//! Early-access door links opened in the default browser.
//!
//! Each command opens meridian.online's early-access page in the default
//! browser, tagged with what the analyst asked for and `share` as the medium.
//! Brightfield sends nothing over the network itself.

/// What the analyst asked for when opening meridian.online's early-access page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Want {
    /// Keep a chart published.
    Publish,
    /// Send a table's rows on a schedule.
    Schedule,
    /// Keep working on one Protocol together (hosted Protocols).
    Collaborate,
    /// Read a large file from a managed dataset instead of shipping it.
    Dataset,
}

impl Want {
    /// The four early-access asks: publish, schedule, collaborate and dataset.
    pub const ALL: [Want; 4] = [
        Want::Publish,
        Want::Schedule,
        Want::Collaborate,
        Want::Dataset,
    ];

    /// The `want` query parameter tag accepted by meridian.online's early-access page.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Want::Publish => "publish",
            Want::Schedule => "schedule",
            Want::Collaborate => "collaborate",
            Want::Dataset => "dataset",
        }
    }

    /// The registered command verb that opens this door link.
    #[must_use]
    pub const fn verb(self) -> &'static str {
        match self {
            Want::Publish => "early-access-publish",
            Want::Schedule => "early-access-schedule",
            Want::Collaborate => "early-access-collaborate",
            Want::Dataset => "early-access-dataset",
        }
    }

    /// Match a registered verb longname to its [`Want`], if it is one of the
    /// four early-access door verbs.
    #[must_use]
    pub fn from_verb(verb: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|want| want.verb() == verb)
    }
}

/// The registered verb longnames for the four early-access door commands, in [`Want::ALL`] order.
pub const VERBS: [&str; 4] = [
    Want::Publish.verb(),
    Want::Schedule.verb(),
    Want::Collaborate.verb(),
    Want::Dataset.verb(),
];

/// The exact early-access URL opened in the default browser for `want`.
#[must_use]
pub fn door_url(want: Want) -> String {
    format!(
        "https://meridian.online/early-access?want={}&utm_source=brightfield&utm_medium=share",
        want.tag()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_want_opens_the_door_with_its_tag() {
        assert_eq!(
            door_url(Want::Publish),
            "https://meridian.online/early-access?want=publish&utm_source=brightfield&utm_medium=share"
        );
        assert_eq!(
            door_url(Want::Schedule),
            "https://meridian.online/early-access?want=schedule&utm_source=brightfield&utm_medium=share"
        );
        assert_eq!(
            door_url(Want::Collaborate),
            "https://meridian.online/early-access?want=collaborate&utm_source=brightfield&utm_medium=share"
        );
        assert_eq!(
            door_url(Want::Dataset),
            "https://meridian.online/early-access?want=dataset&utm_source=brightfield&utm_medium=share"
        );
        for want in Want::ALL {
            assert_eq!(Want::from_verb(want.verb()), Some(want));
        }
        assert_eq!(Want::from_verb("copy-chart-picture"), None);
    }
}
