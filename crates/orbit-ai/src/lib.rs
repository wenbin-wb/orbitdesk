//! OpenAI-compatible AI provider transport, session models, and approval state.

mod client;
mod custom_tools;
mod error;
mod knowledge;
mod session;
mod sse;
mod tools;

pub use client::{
    AiClient, AiProviderConfig, ChatOptions, ChatResponse, ConnectionTest, TokenUsage,
};
pub use custom_tools::{
    CUSTOM_TOOL_REGISTRY_VERSION, CustomToolRegistry, CustomToolShell, CustomToolTemplate,
    MAX_CUSTOM_TOOL_JSON_BYTES, MAX_CUSTOM_TOOLS, MAX_TOOL_AUDIT_EVENTS, TOOL_AUDIT_LOG_VERSION,
    ToolAuditLog, export_tool_audit_csv, export_tool_audit_json, export_tool_audit_markdown,
    posix_shell_escape,
};
pub use error::{AiError, AiResult};
pub use knowledge::{
    DEFAULT_CHUNK_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS, DEFAULT_KNOWLEDGE_BUDGET_CHARS,
    KNOWLEDGE_INDEX_VERSION, KnowledgeBase, KnowledgeChunk, KnowledgeCitation, KnowledgeContext,
    KnowledgeDocument, KnowledgeSearchHit, KnowledgeSourceKind, KnowledgeUpsert,
    MAX_KNOWLEDGE_CHUNKS, MAX_KNOWLEDGE_DOCUMENT_BYTES, MAX_KNOWLEDGE_DOCUMENTS,
    MAX_KNOWLEDGE_PATH_CHARS, MAX_KNOWLEDGE_QUERY_CHARS, MAX_KNOWLEDGE_RESULTS,
    MAX_KNOWLEDGE_SERIALIZED_BYTES, MAX_KNOWLEDGE_TITLE_CHARS, MAX_KNOWLEDGE_TOTAL_BYTES,
    build_knowledge_context,
};
pub use session::{
    CHAT_SESSION_VERSION, ChatMessage, ChatRole, ChatSession, ContextBudget, ContextFit,
    DEFAULT_CONTEXT_BUDGET_CHARS, fit_context, search_sessions,
};
pub use sse::{SseDecoder, SseFrame, StreamEvent};
pub use tools::{
    MAX_TOOL_RESULT_CHARS, MAX_TOOL_ROUNDS, ToolApprovalOutcome, ToolApprovalPolicy,
    ToolApprovalRequest, ToolApprovalScope, ToolAuditAction, ToolAuditEvent, ToolCall,
    ToolDefinition, ToolLoop, ToolPolicyOverride, ToolResult, ToolRisk, ToolTurnSubmission,
    risk_for_tool_name,
};
