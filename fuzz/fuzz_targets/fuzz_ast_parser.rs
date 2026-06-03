#![no_main]

use libfuzzer_sys::fuzz_target;
use nacl_engine::compiler::tokenizer::Tokenizer;
use nacl_engine::compiler::parser::Parser;

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let tokenizer1 = Tokenizer::new(s);
        if let Ok(mut parser) = Parser::new(tokenizer1, 100) {
            let _ = parser.parse_expression(0);
        }
        let tokenizer2 = Tokenizer::new(s);
        if let Ok(mut parser2) = Parser::new(tokenizer2, 100) {
            let _ = parser2.parse_schema();
        }
    }
});
