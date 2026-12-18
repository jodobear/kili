"""Public signed boundary literals. No signing or crypto implementation."""
import hashlib
import json

BOUNDARIES = {65536: {'fields': {'id': '3a603da68d2e24be40d4352d63ef2f977c54072baffc7cb4f0ec933473c2cbe2', 'pubkey': 'f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9', 'created_at': 60, 'kind': 1, 'tags': [], 'sig': 'eb1f6244e1339a8a9b610fb2f3f34cb0e1c5f9122f0a2d324d9a0479140e7ff750026eaa018d147938ebf1d334adc6946049a80e622399241c6915453ae2c712'}, 'content_length': 65192, 'event_sha256': 'bb9f86d5ceedd2da0b2785e06731c9da2fe822e5af8e1d8710a8e877027af092', 'wire_sha256': 'c373b290c77e0cdd3e9557be100182a50c64cc6c351367752ad920758d703b91'}, 65537: {'fields': {'id': '7a63fe0469166cba5baaae921d877e9968efd2fc041a580e217c0db22fe0a747', 'pubkey': 'f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9', 'created_at': 60, 'kind': 1, 'tags': [], 'sig': '66e9cfebc6626fb6b5e4dd386560e1f066ae664b52328201a55cb53fd83df14ddc71a150405a89f040f86b10cc010f8cf5a223811f80be604b2e9448e8907adb'}, 'content_length': 65193, 'event_sha256': 'a9a5f7e6d9a0d29edceffe6d78b3d7484235110ed051c167c2207217ceef938d', 'wire_sha256': '0bc55f16ce3e4db2ab33e4e26a5076f29e533cd7e3a3120a16a11fdeecdff24b'}}

def need(value, message):
    if not value: raise AssertionError(message)

def emitted(size):
    item = BOUNDARIES[size]
    # Preserve exact pinned SDK field order.
    fields = item['fields']
    event = {key: ('x' * item['content_length'] if key == 'content' else fields[key])
             for key in ('id', 'pubkey', 'created_at', 'kind', 'tags', 'content', 'sig')}
    obj = json.dumps(event, ensure_ascii=False, separators=(',', ':')).encode('utf-8')
    wire = json.dumps(['EVENT', event], ensure_ascii=False, sort_keys=True, separators=(',', ':')).encode('utf-8')
    return obj, wire

def verify(size, obj, wire):
    item = BOUNDARIES[size]
    need(len(obj) == size - 10 and len(obj) <= 65536, 'boundary object size')
    need(len(wire) == size, 'boundary wire size')
    need(hashlib.sha256(obj).hexdigest() == item['event_sha256'], 'boundary object hash')
    need(hashlib.sha256(wire).hexdigest() == item['wire_sha256'], 'boundary wire hash')
    need(json.loads(wire) == ['EVENT', json.loads(obj)], 'boundary wire envelope')

def checked(size):
    obj, wire = emitted(size)
    verify(size, obj, wire)
    return json.loads(obj), obj, wire

# Fail before any test or network process starts, also under python -O.
for _size in BOUNDARIES: checked(_size)
