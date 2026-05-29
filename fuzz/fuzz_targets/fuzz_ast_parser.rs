#![no_main]

use libfuzzer_sys::fuzz_target;
use gravitas_engine::compiler::tokenizer::Tokenizer;
use gravitas_engine::compiler::parser::Parser;

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let mut tokenizer = Tokenizer::new(s);
        let mut tokens = Vec::new();
        while let Ok(Some(token)) = tokenizer.next_token() {
            tokens.push(token);
        }
        
        let mut parser = Parser::new(tokens.into_iter(), 100);
        let _ = parser.parse_expression(0);
    }
});
