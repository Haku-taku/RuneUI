use crate::clipboard::ClipboardCommand;

pub(crate) enum HostOperation {
    Clipboard(ClipboardCommand),
    NudgePointer { dx: f32, dy: f32 },
    RequestClose,
}

#[derive(Default)]
pub(crate) struct HostOutput {
    operations: Vec<HostOperation>,
    cursor: Option<ui_core::CursorIcon>,
}

impl HostOutput {
    pub(crate) fn extend_requests(&mut self, requests: Vec<ui_core::cx::HostRequest>) {
        self.operations
            .extend(requests.into_iter().map(|request| match request {
                ui_core::cx::HostRequest::Copy(content) => {
                    HostOperation::Clipboard(ClipboardCommand::Copy {
                        content,
                        kind: crate::clipboard::ClipboardKind::Selection,
                    })
                }
                ui_core::cx::HostRequest::NudgePointer { dx, dy } => {
                    HostOperation::NudgePointer { dx, dy }
                }
                ui_core::cx::HostRequest::Close => HostOperation::RequestClose,
            }));
    }

    pub(crate) fn into_parts(self) -> (Vec<HostOperation>, Option<ui_core::CursorIcon>) {
        (self.operations, self.cursor)
    }

    pub(crate) fn push(&mut self, operation: HostOperation) {
        self.operations.push(operation);
    }

    pub(crate) fn append(&mut self, mut output: Self) {
        self.operations.append(&mut output.operations);
        if output.cursor.is_some() {
            self.cursor = output.cursor;
        }
    }

    pub(crate) fn set_cursor(&mut self, cursor: ui_core::CursorIcon) {
        self.cursor = Some(cursor);
    }

    pub(crate) fn take_clipboard(&mut self) -> Vec<ClipboardCommand> {
        self.operations
            .extract_if(.., |operation| {
                matches!(operation, HostOperation::Clipboard(_))
            })
            .filter_map(|operation| match operation {
                HostOperation::Clipboard(command) => Some(command),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn take_pointer_steps(&mut self) -> Vec<(f32, f32)> {
        self.operations
            .extract_if(.., |operation| {
                matches!(operation, HostOperation::NudgePointer { .. })
            })
            .filter_map(|operation| match operation {
                HostOperation::NudgePointer { dx, dy } => Some((dx, dy)),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn take_close(&mut self) -> bool {
        self.operations
            .extract_if(.., |operation| {
                matches!(operation, HostOperation::RequestClose)
            })
            .count()
            != 0
    }
}
