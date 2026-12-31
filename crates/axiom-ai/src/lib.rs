//! AXIOM AI assistant: a chat per project with a read-only mode (Ask) and a read-write mode
//! (Agent).
//!
//! * [`assistant`]: what the HTTP routes call (threads, starting/cancelling runs, streaming).
//! * [`engine`]: one run: the model is called in a loop and its tool calls are executed as the
//!   user who sent the message, until it answers, asks a question or a limit is reached.
//! * [`toolbox`]: the tools the model can call and their implementation.
//! * [`workspace`]: how the project is shown to the model (item references, outline, item
//!   documents, search).
//! * [`briefing`]: the system prompt and the situation block before a message.
//! * [`live`]: run events on the collaboration bus and the server-sent event stream.
//! * [`store`]: threads and messages in the database (sealed).
//! * model adapters: [`llm`], [`config`], [`message`], [`yaml`].

pub mod assistant;
pub mod briefing;
pub mod config;
pub mod engine;
pub mod live;
pub mod llm;
pub mod message;
pub mod store;
pub mod toolbox;
pub mod workspace;
pub mod yaml;

use message::{Msg, ToolCall, tool_result};

/// Results for the tool calls of an assistant message, in call order, from the messages after
/// it: `(call, content, is_error)`. Calls without a result (cancelled or cut-off runs) get an
/// error result so the conversation stays valid for every provider.
pub fn paired_results<'a>(
    after: &[Msg],
    calls: &'a [ToolCall],
) -> Vec<(&'a ToolCall, String, bool)> {
    calls
        .iter()
        .map(|c| match tool_result(after, c) {
            Some(r) => (c, r.content.clone(), r.status == "error"),
            None => (
                c,
                "The run stopped, and it is not known whether this call was carried out. \
                 Check before you repeat it."
                    .to_string(),
                true,
            ),
        })
        .collect()
}
