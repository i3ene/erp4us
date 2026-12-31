#!/usr/bin/env python3
"""Announce shipments to a parcel service with CSV files and note the tracking numbers.

Most parcel services take a CSV file with addresses on their website and give one back with the
tracking numbers. This program writes the first and reads the second:

    NABS_URL=https://erp.example.com NABS_TOKEN_URL=https://erp.example.com/realms/nabs/protocol/openid-connect/token \\
    NABS_CLIENT_ID=api-0f3c9a2b NABS_CLIENT_SECRET=... \\
    NABS_TENANT=<tenant id> NABS_ORGANIZATION=<organization id> \\
    python3 tools/examples/parcel-service-csv.py announce addresses.csv

    python3 tools/examples/parcel-service-csv.py note tracking.csv --carrier DHL

"announce" lists every shipment without a tracking number; --after DN-00000120 leaves out older
ones. "note" needs the columns reference (the delivery note number) and tracking_number; a shipment
in several parcels has one row for each. A shipment that has tracking numbers already stays as it is.
"""

import argparse
import csv
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request

COLUMNS = ("reference", "name", "street", "postal_code", "city", "country")


def request(url, headers, data=None, method=None):
    message = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(message, timeout=30) as response:
            return json.loads(response.read())
    except urllib.error.HTTPError as error:
        sys.exit(f"{message.get_method()} {urllib.parse.urlsplit(url).path} refused ({error.code})")
    except urllib.error.URLError as error:
        sys.exit(f"{urllib.parse.urlsplit(url).netloc} cannot be reached: {error.reason}")


def connect():
    env = {key: os.environ.get(key, "") for key in (
        "NABS_URL", "NABS_TOKEN_URL", "NABS_CLIENT_ID", "NABS_CLIENT_SECRET", "NABS_TENANT", "NABS_ORGANIZATION")}
    missing = [key for key, value in env.items() if not value]
    if missing:
        sys.exit("set " + ", ".join(missing))
    token = request(env["NABS_TOKEN_URL"], {"Content-Type": "application/x-www-form-urlencoded"},
                    urllib.parse.urlencode({
                        "grant_type": "client_credentials", "client_id": env["NABS_CLIENT_ID"],
                        "client_secret": env["NABS_CLIENT_SECRET"]}).encode())
    headers = {"Authorization": "Bearer " + token["access_token"], "Content-Type": "application/json",
               "X-Nabs-Tenant": env["NABS_TENANT"], "X-Nabs-Organization": env["NABS_ORGANIZATION"]}

    def call(path, body=None):
        return request(env["NABS_URL"].rstrip("/") + path, headers,
                       None if body is None else json.dumps(body).encode(), "GET" if body is None else "PUT")
    return call


def unannounced(call, after):
    """Every shipment without a tracking number, oldest first."""
    while True:
        query = {"without_parcels": "true", **({"after": after} if after else {})}
        page = call("/v1/inventory/shipments?" + urllib.parse.urlencode(query))
        yield from page["items"]
        after = page.get("next_after")
        if not after:
            return


def recipient(shipment, order):
    customer = order["customer"]
    address = customer["profile"]["delivery_address"]
    return {
        "reference": shipment["delivery_note_number"],
        "name": customer.get("delivery_name") or customer["name"],
        **{key: address[key] for key in ("street", "postal_code", "city", "country")},
    }


def announce(call, args):
    rows = [recipient(shipment, call("/v1/sales/orders/" + shipment["sales_order_id"]))
            for shipment in unannounced(call, args.after)]
    with open(args.csv, "w", newline="", encoding="utf-8-sig") as file:
        writer = csv.DictWriter(file, COLUMNS, delimiter=";")
        writer.writeheader()
        writer.writerows(rows)
    print(f"{len(rows)} shipments written to {args.csv}")


def note(call, args):
    with open(args.csv, newline="", encoding="utf-8-sig") as file:
        text = file.read()
    parcels = {}
    dialect = csv.Sniffer().sniff(text[:2048], delimiters=",;\t")
    for number, row in enumerate(csv.DictReader(text.splitlines(), dialect=dialect), start=2):
        reference, tracking = ((row.get(key) or "").strip() for key in ("reference", "tracking_number"))
        if not reference or not tracking:
            sys.exit(f"line {number}: reference and tracking_number are needed")
        parcels.setdefault(reference, []).append({"carrier": args.carrier, "tracking_number": tracking})
    for shipment in unannounced(call, args.after):
        found = parcels.pop(shipment["delivery_note_number"], None)
        if found:
            call(f"/v1/inventory/shipments/{shipment['shipment_id']}/parcels", {"parcels": found})
            print(f"{shipment['delivery_note_number']}: {len(found)} noted")
    for reference in parcels:
        print(f"{reference}: left alone, it is unknown or has tracking numbers already")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("step", choices=("announce", "note"))
    parser.add_argument("csv", help="the file to write (announce) or to read (note)")
    parser.add_argument("--after", help="only shipments after this delivery note, such as DN-00000120")
    parser.add_argument("--carrier", help="who carries the parcels; needed for note")
    args = parser.parse_args()
    if args.step == "note" and not args.carrier:
        parser.error("note needs --carrier")
    (announce if args.step == "announce" else note)(connect(), args)


if __name__ == "__main__":
    main()
