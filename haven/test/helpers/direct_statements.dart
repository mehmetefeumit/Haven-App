import 'package:analyzer/dart/ast/ast.dart';
import 'package:analyzer/dart/ast/visitor.dart';

/// The expression statements [block] always runs, in order, as source and
/// where each begins: its own direct ones, up to the first statement that can
/// return or throw. One inside an `if`, a loop, a `try` or a closure is not
/// among them, so a call a guard finds here cannot sit in a dead branch.
List<({String source, int offset})> directStatements(Block block) {
  final found = <({String source, int offset})>[];
  for (final statement in block.statements) {
    final leaves = _Leaves();
    statement.accept(leaves);
    if (leaves.found) break;
    if (statement is ExpressionStatement) {
      found.add((
        source: statement.expression.toSource(),
        offset: statement.offset,
      ));
    }
  }
  return found;
}

/// Where [word] first stands in [block] as a token of its own, or `null`:
/// never one inside a string, a comment or a longer name.
int? firstToken(Block block, String word) {
  for (
    var token = block.beginToken;
    token != block.endToken;
    token = token.next!
  ) {
    if (token.lexeme == word) return token.offset;
  }
  return null;
}

class _Leaves extends RecursiveAstVisitor<void> {
  bool found = false;

  @override
  void visitReturnStatement(ReturnStatement node) => found = true;

  @override
  void visitThrowExpression(ThrowExpression node) => found = true;

  @override
  void visitRethrowExpression(RethrowExpression node) => found = true;

  // A closure's return or throw ends the closure alone.
  @override
  void visitFunctionExpression(FunctionExpression node) {}
}
