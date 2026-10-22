use std::str::FromStr;

use crate::error::ParseError;

/// A quantity compared between variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MeasureId {
    PassRate,
    InputTokens,
    OutputTokens,
    Cost,
    Time,
    Effort,
}

impl FromStr for MeasureId {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pass_rate" => Ok(Self::PassRate),
            "input_tokens" => Ok(Self::InputTokens),
            "output_tokens" => Ok(Self::OutputTokens),
            "cost" => Ok(Self::Cost),
            "time" => Ok(Self::Time),
            "effort" => Ok(Self::Effort),
            other => Err(ParseError::UnknownMeasure(other.to_owned())),
        }
    }
}
