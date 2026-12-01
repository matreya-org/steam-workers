//! Ошибки программы. Код выхода: 0 успех, 2 отказ охраны, 3 сеть, 4 нет нужной программы, 5 остановка по расходу.
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SwError {
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Network(String),
    #[error("{0}")]
    Missing(String),
    #[error("{0}")]
    Halted(String),
}

impl SwError {
    pub fn code(&self) -> i32 {
        match self {
            SwError::Refused(_) => 2,
            SwError::Network(_) => 3,
            SwError::Missing(_) => 4,
            SwError::Halted(_) => 5,
        }
    }
}

pub fn refused<T>(msg: impl Into<String>) -> anyhow::Result<T> {
    Err(SwError::Refused(msg.into()).into())
}

pub fn network(msg: impl Into<String>) -> anyhow::Error {
    SwError::Network(msg.into()).into()
}
