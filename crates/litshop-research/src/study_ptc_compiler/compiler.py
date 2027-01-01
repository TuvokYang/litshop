# Isolated host-owned driver: compile plugin text as data; never import or run it.
import ast, json, sys
source = sys.stdin.buffer.read(65537)
issues = []
try:
    text = source.decode('utf-8')
    tree = ast.parse(text, filename='main.py', mode='exec')
    compile(tree, 'main.py', 'exec', dont_inherit=True, optimize=0)
    if not any(isinstance(fn, ast.FunctionDef) and fn.name == 'run'
               and len(fn.args.posonlyargs) + len(fn.args.args) == 2
               and not fn.args.vararg and not fn.args.kwarg and not fn.args.kwonlyargs
               for fn in tree.body):
        issues.append(dict(code='ENTRY', line=1, column=1))
except (SyntaxError, ValueError, RecursionError) as e:
    issues.append(dict(code='PY_SYNTAX', line=max(1,getattr(e,'lineno',1) or 1),
                       column=max(1,getattr(e,'offset',1) or 1)))
print(json.dumps(dict(compiler='py-%s.%s.%s' % sys.version_info[:3],issues=issues,output=None)))
