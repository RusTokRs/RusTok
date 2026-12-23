//! A native owner's declared persistent subscription requirement.
//! This is inventory metadata, not authority to open a broker or run a worker.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsumerEnableFlag {
    Always,
    DefaultOff {
        name: &'static str,
        extended_boolean: bool,
    },
}

impl ConsumerEnableFlag {
    pub fn parse(self, value: &str) -> Result<bool, String> {
        let Self::DefaultOff {
            name,
            extended_boolean,
        } = self
        else {
            return Ok(true);
        };
        match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" => Ok(true),
            "0" | "false" => Ok(false),
            "yes" | "on" if extended_boolean => Ok(true),
            "no" | "off" if extended_boolean => Ok(false),
            _ => Err(if extended_boolean {
                format!("{name} must be a boolean value")
            } else {
                format!("{name} must be true/false or 1/0")
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersistentEventConsumerDeclaration {
    pub worker: &'static str,
    pub topic: &'static str,
    pub group: &'static str,
    pub enable: ConsumerEnableFlag,
}
