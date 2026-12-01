/* Bounded witness for the one-item function/call/conditional/for grammar. */
%define lr.type canonical-lr
%token DEF EXTERN IDENT NUMBER PLUS MINUS STAR SLASH LT ASSIGN LPAREN RPAREN COMMA IF THEN ELSE FOR IN
%start top_level
%%
top_level: definition | external | expr ;
definition: DEF prototype expr ;
external: EXTERN prototype ;
prototype: IDENT LPAREN opt_parameters RPAREN ;
opt_parameters: %empty | parameters ;
parameters: IDENT | parameters COMMA IDENT ;
arguments: expr | arguments COMMA expr ;
expr: conditional | for_expression | comparison ;
conditional: IF expr THEN expr ELSE expr ;
for_expression: FOR IDENT ASSIGN expr COMMA expr opt_step IN expr ;
opt_step: %empty | COMMA expr ;
comparison: additive | additive LT additive ;
additive: additive PLUS term | additive MINUS term | term ;
term: term STAR factor | term SLASH factor | factor ;
factor: MINUS factor
      | NUMBER
      | IDENT opt_call_suffix
      | LPAREN expr RPAREN
      ;
opt_call_suffix: %empty | LPAREN opt_arguments RPAREN ;
opt_arguments: %empty | arguments ;
%%
