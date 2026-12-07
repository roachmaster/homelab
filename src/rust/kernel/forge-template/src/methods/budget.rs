use crate::{model, Limits, TemplateError, Value};

pub(crate) struct MethodBudget {
    pub(crate) limits: Limits,
    pub(crate) remaining: usize,
}
impl MethodBudget {
    pub(crate) fn tick(&mut self) -> Result<(), TemplateError> {
        self.charge(1)
    }
    pub(crate) fn charge(&mut self, count: usize) -> Result<(), TemplateError> {
        self.remaining = self
            .remaining
            .checked_sub(count)
            .ok_or(TemplateError::Limit("work steps"))?;
        Ok(())
    }
    pub(crate) fn push(&mut self, target: &mut String, text: &str) -> Result<(), TemplateError> {
        if target.len() > self.limits.max_data_bytes
            || text.len() > self.limits.max_data_bytes - target.len()
        {
            return Err(TemplateError::Limit("method value bytes"));
        }
        self.charge(text.len())?;
        target.push_str(text);
        Ok(())
    }
    pub(crate) fn validate(&mut self, value: &Value) -> Result<(), TemplateError> {
        model::validate_value(value, self.limits)?;
        self.measure(value)
    }
    fn measure(&mut self, value: &Value) -> Result<(), TemplateError> {
        self.tick()?;
        match value {
            Value::Text(text) => self.charge(text.len())?,
            Value::List(items) => {
                for item in items {
                    self.measure(item)?;
                }
            }
            Value::Object(items) => {
                for (key, item) in items {
                    self.charge(key.len())?;
                    self.measure(item)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    pub(crate) fn copy(&mut self, value: &Value) -> Result<Value, TemplateError> {
        self.validate(value)?;
        Ok(value.clone())
    }
}
