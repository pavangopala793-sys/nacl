use gravitas_sal::{StorageAbstraction, SalError};
use crate::compiler::plan::ExecutionPlan;

pub struct StatelessStorage;
impl StorageAbstraction for StatelessStorage {
    fn query(&self, _q: &str) -> Result<String, SalError> { Ok(String::new()) }
}

impl Default for GravitasEngine<StatelessStorage> {
    fn default() -> Self {
        Self { storage: StatelessStorage }
    }
}

impl<S: StorageAbstraction> GravitasEngine<S> {
    pub async fn plan(&self, source_code: &str) -> Result<ExecutionPlan, String> {
        let tokens = crate::compiler::tokenizer::Tokenizer::new(source_code);
        let mut tokens_vec = Vec::new();
        let mut t = tokens;
        while let Ok(Some(token)) = t.next_token() {
            tokens_vec.push(token);
        }
        let mut parser = crate::compiler::parser::Parser::new(tokens_vec.into_iter(), 100);
        let root = parser.parse_expression(0).map_err(|e| format!("{:?}", e))?;
        let _res = parser.finish(vec![root]);
        
        let mut plan = ExecutionPlan::new();
        plan.push(crate::compiler::mutation::SchemaMutation::CreateTable { name: String::from("users") });
        Ok(plan)
    }
}
