use serde_json::Value;

#[derive(Clone, Copy)]
pub enum EmailField {
    Host,
    Port,
    Username,
    From,
}

impl EmailField {
    fn key(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Port => "port",
            Self::Username => "username",
            Self::From => "from",
        }
    }

    fn parent(self) -> Option<&'static str> {
        match self {
            Self::From => None,
            _ => Some("smtp"),
        }
    }

    // Existing tenant documents can have flat SMTP keys from either admin.
    // Edit the observed field in place; never erase other configuration by
    // interpreting a different shape as an empty form.
    fn location(
        self,
        settings: &serde_json::Map<String, Value>,
    ) -> (Option<&'static str>, &'static str) {
        let (snake, camel) = match self {
            Self::Host => ("smtp_host", "smtpHost"),
            Self::Port => ("smtp_port", "smtpPort"),
            Self::Username => ("smtp_username", "smtpUsername"),
            Self::From => ("from_address", "from"),
        };
        let canonical = self.parent().map_or_else(
            || settings.contains_key(self.key()),
            |key| {
                settings
                    .get(key)
                    .and_then(Value::as_object)
                    .is_some_and(|smtp| smtp.contains_key(self.key()))
            },
        );
        if canonical {
            (self.parent(), self.key())
        } else if settings.contains_key(snake) {
            (None, snake)
        } else if settings.contains_key(camel) {
            (None, camel)
        } else {
            (self.parent(), self.key())
        }
    }

    pub fn display(self, settings: &Value) -> String {
        let Some(root) = settings.as_object() else {
            return String::new();
        };
        let (parent, key) = self.location(root);
        let value = parent.map_or_else(
            || root.get(key),
            |section| root.get(section).and_then(|value| value.get(key)),
        );
        match value {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(number)) => number.to_string(),
            _ => String::new(),
        }
    }
}

#[derive(Clone, Default)]
pub struct EmailEdits {
    pub host: Option<String>,
    pub port: Option<String>,
    pub username: Option<String>,
    pub from: Option<String>,
}

impl EmailEdits {
    pub fn get(&self, field: EmailField) -> Option<&str> {
        match field {
            EmailField::Host => &self.host,
            EmailField::Port => &self.port,
            EmailField::Username => &self.username,
            EmailField::From => &self.from,
        }
        .as_deref()
    }

    pub fn set(&mut self, field: EmailField, value: String) {
        *match field {
            EmailField::Host => &mut self.host,
            EmailField::Port => &mut self.port,
            EmailField::Username => &mut self.username,
            EmailField::From => &mut self.from,
        } = Some(value);
    }

    pub fn apply(&self, base: &Value) -> Result<Value, &'static str> {
        let mut document = base.clone();
        let root = document.as_object_mut().ok_or("email.error")?;
        for field in [
            EmailField::Host,
            EmailField::Port,
            EmailField::Username,
            EmailField::From,
        ] {
            let Some(edit) = self.get(field) else {
                continue;
            };
            let value = if matches!(field, EmailField::Port) {
                Value::from(
                    edit.trim()
                        .parse::<u16>()
                        .ok()
                        .filter(|port| *port > 0)
                        .ok_or("email.invalidPort")?,
                )
            } else {
                Value::String(edit.trim().to_owned())
            };
            let (parent, key) = field.location(root);
            if let Some(parent) = parent {
                root.entry(parent)
                    .or_insert_with(|| Value::Object(Default::default()))
                    .as_object_mut()
                    .ok_or("email.error")?
                    .insert(key.to_owned(), value);
            } else {
                root.insert(key.to_owned(), value);
            }
        }
        Ok(document)
    }
}
