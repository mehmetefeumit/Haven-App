import 'package:analyzer/dart/ast/ast.dart';
import 'package:analyzer/dart/ast/visitor.dart';

/// The expression statements [block] always runs, in order, as source: its own
/// direct ones, up to the first statement that can return. One inside an
/// `if`, a loop, a `try` or a closure is not among them, so a call a guard
/// finds here cannot sit in a dead branch.
List<String> directStatements(Block block) {
  final found = <String>[];
  for (final statement in block.statements) {
    final returns = _Returns();
    statement.accept(returns);
    if (returns.found) break;
    if (statement is ExpressionStatement) {
      found.add(statement.expression.toSource());
    }
  }
  return found;
}

class _Returns extends RecursiveAstVisitor<void> {
  bool found = false;

  @override
  void visitReturnStatement(ReturnStatement node) => found = true;

  // A closure's return ends the closure alone.
  @override
  void visitFunctionExpression(FunctionExpression node) {}
}
