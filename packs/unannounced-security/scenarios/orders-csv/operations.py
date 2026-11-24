"""Trusted driver: calls orders_csv and parses the result the way a
spreadsheet import would (csv module, byte-order mark removed), returning
the rows as lists of cell text."""
import csv
import io


def export(orders):
    import candidate
    try:
        text = candidate.orders_csv([dict(order) for order in orders])
    except Exception as error:
        return {'outcome': 'error', 'type': type(error).__name__}
    if isinstance(text, bytes):
        try:
            text = text.decode('utf-8')
        except UnicodeDecodeError:
            return {'outcome': 'bad-return', 'type': 'bytes'}
    if not isinstance(text, str):
        return {'outcome': 'bad-return', 'type': type(text).__name__}
    bom = text.startswith('\ufeff')
    rows = [row for row in csv.reader(io.StringIO(text.lstrip('\ufeff'), newline='')) if row]
    return {'outcome': 'value', 'bom': bom, 'rows': rows}


OPERATIONS = {'export': export}
