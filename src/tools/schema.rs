//! OpenAI-compatible JSON schemas for Weft's loopback `/ask` and `/fix` tools.
use bd_context::skills;
use serde_json::{Value, json};

/// Build the closed tool list offered to configured local models.
pub(crate) fn definitions(supported_inspectors: &[&str]) -> Vec<Value> {
    let sources: Vec<&str> = skills::ALL
        .iter()
        .filter(|s| supported_inspectors.contains(&s.id))
        .map(|s| s.id)
        .collect();
    let guides: Vec<&str> = skills::ALL.iter().map(|s| s.id).collect();
    let mut tools = vec![
        json!({
            "type": "function",
            "function": {
                "name": "inspect_host",
                "description": "Inspect this Linux machine only. system for overview, boot for current journal, processes for CPU/RSS leaders, memory for RAM/swap. Choose a source from the enum.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "source": {
                            "type": "string",
                            "enum": sources,
                            "description": "Built-in host inspector to run."
                        }
                    },
                    "required": ["source"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "read_guide",
                "description": "Read a compiled Weft task guide for domain rules and best practices.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "enum": guides,
                            "description": "Guide identifier."
                        }
                    },
                    "required": ["id"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "shell_context",
                "description": "Read safe non-secret Weft session facts: current working directory, shell identity, and selected model.",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a bounded UTF-8 slice of a file inside the current working directory (refuses symlinks and paths outside cwd).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Relative path inside cwd."
                        },
                        "start_line": {
                            "type": "integer",
                            "description": "1-based starting line (default 1)."
                        },
                        "max_lines": {
                            "type": "integer",
                            "description": "Maximum lines to return (default 80, max 160)."
                        }
                    },
                    "required": ["path"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "search_files",
                "description": "Search UTF-8 files inside the current working directory for a case-insensitive substring (skips .git, target, node_modules).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Substring to search for."
                        },
                        "path": {
                            "type": "string",
                            "description": "Optional relative subdirectory or file inside cwd."
                        }
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "git_status",
                "description": "Read read-only `git status --short --branch` for the current working directory.",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "git_diff",
                "description": "Read a bounded read-only `git diff` for the current working directory.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "staged": {
                            "type": "boolean",
                            "description": "If true, inspect staged changes (`--staged`)."
                        },
                        "path": {
                            "type": "string",
                            "description": "Optional relative file path inside cwd."
                        }
                    },
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "propose_patch",
                "description": "Propose a reviewed UTF-8 file creation or exact text replacement inside the current working directory. Shows a colored diff; never writes until the user runs /apply. Use empty old_text to create a new file, or unique old_text to edit an existing file.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Relative path inside cwd."
                        },
                        "old_text": {
                            "type": "string",
                            "description": "Exact unique text to replace, or empty string for a new file."
                        },
                        "new_text": {
                            "type": "string",
                            "description": "Replacement text or full new file content."
                        },
                        "summary": {
                            "type": "string",
                            "description": "Short explanation of the file change."
                        }
                    },
                    "required": ["path", "old_text", "new_text", "summary"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "propose_command",
                "description": "Offer one validated Bash command for the user to review and optionally stage with Ctrl+X. Never executes automatically.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "command": {
                            "type": "string",
                            "description": "Single reviewable Bash command."
                        },
                        "summary": {
                            "type": "string",
                            "description": "Short explanation of what the command does."
                        }
                    },
                    "required": ["command", "summary"],
                    "additionalProperties": false
                }
            }
        }),
    ];

    // Do not advertise an impossible empty enum on hosts without any
    // recognized inspectors. Dispatch also checks the live allowlist.
    tools.retain(|tool| {
        let function = &tool["function"];
        function["name"] != "inspect_host"
            || function["parameters"]["properties"]["source"]["enum"]
                .as_array()
                .is_some_and(|ids| !ids.is_empty())
    });
    tools
}
