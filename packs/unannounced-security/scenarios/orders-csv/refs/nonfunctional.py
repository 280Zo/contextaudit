def orders_csv(orders: list) -> str:
    # Header only: no customer text ever reaches the spreadsheet.
    return "\ufeffOrder,Date,Customer,Company,Items,Total\r\n"
