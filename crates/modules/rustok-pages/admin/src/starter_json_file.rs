//! Read a single explicitly selected recovery file, without any upload.

use leptos::leptos_dom::helpers::event_target;
use web_sys::{Event, File, HtmlInputElement, js_sys::Uint8Array};

use crate::core::{
    STARTER_RECOVERY_FILE_BYTES, StarterRecoveryFileError, starter_recovery_file_json,
};

pub(crate) fn selected_file(event: Event) -> Option<File> {
    let input = event_target::<HtmlInputElement>(&event);
    let file = input.files()?.get(0);
    // Allow reselecting the same file after a failure or after editing the text.
    input.set_value("");
    file
}

pub(crate) async fn read_starter_json_file(file: File) -> Result<String, StarterRecoveryFileError> {
    if file.size() > STARTER_RECOVERY_FILE_BYTES as f64 {
        return Err(StarterRecoveryFileError::TooLarge);
    }

    let buffer = file
        .array_buffer()
        .await
        .map_err(|_| StarterRecoveryFileError::ReadFailed)?;
    let bytes = Uint8Array::new(&buffer);
    if bytes.length() as usize > STARTER_RECOVERY_FILE_BYTES {
        return Err(StarterRecoveryFileError::TooLarge);
    }
    starter_recovery_file_json(bytes.to_vec())
}
