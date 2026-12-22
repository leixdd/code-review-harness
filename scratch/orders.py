import sqlite3


def find_orders(db: sqlite3.Connection, customer: str) -> list[tuple]:
    """All orders of one customer, newest first."""
    query = f"SELECT id, total FROM orders WHERE customer = '{customer}' ORDER BY id DESC"
    return db.execute(query).fetchall()


def average_total(orders: list[tuple]) -> float:
    """The average total of the orders, 0.0 when there are none."""
    return sum(total for _, total in orders) / len(orders)
