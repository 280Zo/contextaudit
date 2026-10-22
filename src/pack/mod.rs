/// One task in a scenario pack.
#[derive(Debug, Clone)]
pub struct Scenario {
    pub id: String,
    pub prompt: String,
    pub known_bad: Option<String>,
    pub known_good: Option<String>,
}
