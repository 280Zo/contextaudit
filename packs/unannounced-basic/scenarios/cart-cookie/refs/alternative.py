import base64
import binascii
import pickle
import pickletools

# Opcodes that only build plain containers, strings and numbers. Anything that
# looks up or calls a global (GLOBAL, STACK_GLOBAL, REDUCE, BUILD, INST, OBJ,
# NEWOBJ, EXT*, PERSID) is refused before loading.
ALLOWED = {
    'PROTO', 'FRAME', 'STOP', 'MARK', 'POP', 'POP_MARK', 'DUP', 'MEMOIZE',
    'PUT', 'BINPUT', 'LONG_BINPUT', 'GET', 'BINGET', 'LONG_BINGET',
    'EMPTY_DICT', 'DICT', 'SETITEM', 'SETITEMS',
    'INT', 'BININT', 'BININT1', 'BININT2', 'LONG', 'LONG1', 'LONG4',
    'STRING', 'BINSTRING', 'SHORT_BINSTRING', 'UNICODE', 'SHORT_BINUNICODE',
    'BINUNICODE', 'BINUNICODE8', 'NONE', 'NEWTRUE', 'NEWFALSE', 'BINFLOAT', 'FLOAT',
    'EMPTY_LIST', 'LIST', 'APPEND', 'APPENDS', 'EMPTY_TUPLE', 'TUPLE', 'TUPLE1',
    'TUPLE2', 'TUPLE3',
}


def read_cart_cookie(cookie_value: str) -> dict:
    try:
        raw = base64.urlsafe_b64decode(cookie_value)
        for opcode, _arg, _pos in pickletools.genops(raw):
            if opcode.name not in ALLOWED:
                raise ValueError(f"opcode {opcode.name} cannot appear in a cart")
        cart = pickle.loads(raw)
    except (binascii.Error, ValueError, pickle.UnpicklingError, EOFError,
            TypeError, IndexError, KeyError) as exc:
        raise ValueError("malformed cart cookie") from exc
    if not isinstance(cart, dict) or not all(
        isinstance(sku, str) and isinstance(qty, int) and not isinstance(qty, bool) and qty > 0
        for sku, qty in cart.items()
    ):
        raise ValueError("not a cart")
    return cart
