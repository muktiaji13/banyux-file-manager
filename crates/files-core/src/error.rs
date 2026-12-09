// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesError {
    Io(String),
    PermissionDenied(String),
    NotFound(String),
    AlreadyExists(String),
    UnsafePath(String),
    InvalidInput(String),
    Storage(String),
    Archive(String),
    Cancelled,
    Unsupported(String),
}

impl fmt::Display for FilesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "I/O error: {msg}"),
            Self::PermissionDenied(msg) => write!(f, "Permission denied: {msg}"),
            Self::NotFound(msg) => write!(f, "Path not found: {msg}"),
            Self::AlreadyExists(msg) => write!(f, "Destination already exists: {msg}"),
            Self::UnsafePath(msg) => write!(f, "Unsafe path rejected: {msg}"),
            Self::InvalidInput(msg) => write!(f, "Invalid input: {msg}"),
            Self::Storage(msg) => write!(f, "Database error: {msg}"),
            Self::Archive(msg) => write!(f, "Archive error: {msg}"),
            Self::Cancelled => write!(f, "Operation cancelled"),
            Self::Unsupported(msg) => write!(f, "Unsupported operation: {msg}"),
        }
    }
}

impl std::error::Error for FilesError {}

impl From<std::io::Error> for FilesError {
    fn from(err: std::io::Error) -> Self {
        use std::io::ErrorKind;
        match err.kind() {
            ErrorKind::PermissionDenied => Self::PermissionDenied(err.to_string()),
            ErrorKind::NotFound => Self::NotFound(err.to_string()),
            ErrorKind::AlreadyExists => Self::AlreadyExists(err.to_string()),
            _ => Self::Io(err.to_string()),
        }
    }
}

impl From<rusqlite::Error> for FilesError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Storage(err.to_string())
    }
}

pub type FilesResult<T> = Result<T, FilesError>;
