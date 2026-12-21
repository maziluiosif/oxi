use crate::model::{AssistantBlock, ChatMessage, UserAttachment};

pub fn dedupe_trailing_duplicate_messages(messages: &mut Vec<ChatMessage>) {
    while let Some(new_len) = trailing_duplicate_pair_prefix_len(messages) {
        messages.truncate(new_len);
    }
}

fn trailing_duplicate_pair_prefix_len(messages: &[ChatMessage]) -> Option<usize> {
    if messages.len() < 4 || !messages.len().is_multiple_of(2) {
        return None;
    }

    let half = messages.len() / 2;
    if messages[..half]
        .iter()
        .zip(&messages[half..])
        .all(|(left, right)| {
            (left.msg_id == right.msg_id
                || (left.msg_id.starts_with("legacy-") && right.msg_id.starts_with("legacy-")))
                && chat_messages_equal(left, right)
        })
    {
        Some(half)
    } else {
        None
    }
}

pub fn chat_messages_equal(left: &ChatMessage, right: &ChatMessage) -> bool {
    if left.role != right.role || left.text != right.text || left.streaming != right.streaming {
        return false;
    }
    user_attachments_equal(&left.attachments, &right.attachments)
        && assistant_blocks_equal(&left.blocks, &right.blocks)
}

fn user_attachments_equal(left: &[UserAttachment], right: &[UserAttachment]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| match (left, right) {
                (
                    UserAttachment::Image {
                        mime: left_mime,
                        data: left_data,
                    },
                    UserAttachment::Image {
                        mime: right_mime,
                        data: right_data,
                    },
                ) => left_mime == right_mime && left_data == right_data,
                (
                    UserAttachment::Text { name: a, text: b },
                    UserAttachment::Text { name: c, text: d },
                ) => a == c && b == d,
                _ => false,
            })
}

fn assistant_blocks_equal(left: &[AssistantBlock], right: &[AssistantBlock]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| match (left, right) {
                (AssistantBlock::Thinking(left), AssistantBlock::Thinking(right)) => left == right,
                (AssistantBlock::Answer(left), AssistantBlock::Answer(right)) => left == right,
                (
                    AssistantBlock::Tool {
                        tool_call_id: left_tool_call_id,
                        name: left_name,
                        args_summary: left_args_summary,
                        output: left_output,
                        diff: left_diff,
                        is_error: left_is_error,
                        full_output_path: left_full_output_path,
                        output_truncated: left_output_truncated,
                        metadata: left_metadata,
                    },
                    AssistantBlock::Tool {
                        tool_call_id: right_tool_call_id,
                        name: right_name,
                        args_summary: right_args_summary,
                        output: right_output,
                        diff: right_diff,
                        is_error: right_is_error,
                        full_output_path: right_full_output_path,
                        output_truncated: right_output_truncated,
                        metadata: right_metadata,
                    },
                ) => {
                    left_metadata == right_metadata
                        && left_tool_call_id == right_tool_call_id
                        && left_name == right_name
                        && left_args_summary == right_args_summary
                        && left_output == right_output
                        && left_diff == right_diff
                        && left_is_error == right_is_error
                        && left_full_output_path == right_full_output_path
                        && left_output_truncated == right_output_truncated
                }
                _ => false,
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MsgRole;

    fn user(text: &str) -> ChatMessage {
        ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::User,
            text: text.into(),
            is_summary: false,
            attachments: vec![],
            blocks: vec![],
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        }
    }

    fn assistant(answer: &str) -> ChatMessage {
        ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::Assistant,
            text: String::new(),
            is_summary: false,
            attachments: vec![],
            blocks: vec![AssistantBlock::Answer(answer.into())],
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        }
    }

    #[test]
    fn dedupe_removes_exact_duplicate_halves() {
        let pair = [user("hi"), assistant("hello")];
        let mut msgs: Vec<_> = pair.iter().cycle().take(4).cloned().collect();
        dedupe_trailing_duplicate_messages(&mut msgs);
        assert_eq!(msgs.len(), 2);
    }

    #[test]
    fn repeated_text_with_distinct_ids_is_not_a_duplicate() {
        let mut messages = vec![user("hi"), assistant("ok"), user("hi"), assistant("ok")];
        dedupe_trailing_duplicate_messages(&mut messages);
        assert_eq!(messages.len(), 4);
    }

    #[test]
    fn dedupe_keeps_non_duplicates() {
        let mut msgs = vec![
            user("hi"),
            assistant("hello"),
            user("bye"),
            assistant("goodbye"),
        ];
        dedupe_trailing_duplicate_messages(&mut msgs);
        assert_eq!(msgs.len(), 4);
    }

    #[test]
    fn dedupe_handles_empty() {
        let mut msgs: Vec<ChatMessage> = vec![];
        dedupe_trailing_duplicate_messages(&mut msgs);
        assert!(msgs.is_empty());
    }

    #[test]
    fn dedupe_handles_odd_count() {
        let mut msgs = vec![user("hi"), assistant("hello"), user("extra")];
        dedupe_trailing_duplicate_messages(&mut msgs);
        assert_eq!(msgs.len(), 3);
    }

    #[test]
    fn dedupe_quadruple_reduces_to_single() {
        let pair = [user("hi"), assistant("hello")];
        let mut msgs: Vec<_> = pair.iter().cycle().take(8).cloned().collect();
        dedupe_trailing_duplicate_messages(&mut msgs);
        // 8 -> 4 -> 2
        assert_eq!(msgs.len(), 2);
    }

    #[test]
    fn chat_messages_equal_different_text() {
        let a = user("hello");
        let b = user("world");
        assert!(!chat_messages_equal(&a, &b));
    }

    #[test]
    fn chat_messages_equal_different_roles() {
        let a = user("hi");
        let b = assistant("hi");
        assert!(!chat_messages_equal(&a, &b));
    }

    #[test]
    fn chat_messages_equal_same_content() {
        let a = user("same");
        let b = user("same");
        assert!(chat_messages_equal(&a, &b));
    }

    #[test]
    fn chat_messages_equal_with_attachments() {
        let a = ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::User,
            text: "img".into(),
            is_summary: false,
            attachments: vec![UserAttachment::Image {
                mime: "image/png".into(),
                data: vec![1, 2, 3],
            }],
            blocks: vec![],
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        };
        let b = ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::User,
            text: "img".into(),
            is_summary: false,
            attachments: vec![UserAttachment::Image {
                mime: "image/png".into(),
                data: vec![1, 2, 3],
            }],
            blocks: vec![],
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        };
        assert!(chat_messages_equal(&a, &b));
    }

    #[test]
    fn chat_messages_equal_different_attachments() {
        let a = ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::User,
            text: "img".into(),
            is_summary: false,
            attachments: vec![UserAttachment::Image {
                mime: "image/png".into(),
                data: vec![1, 2, 3],
            }],
            blocks: vec![],
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        };
        let b = ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::User,
            text: "img".into(),
            is_summary: false,
            attachments: vec![UserAttachment::Image {
                mime: "image/jpeg".into(),
                data: vec![4, 5, 6],
            }],
            blocks: vec![],
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        };
        assert!(!chat_messages_equal(&a, &b));
    }
}
