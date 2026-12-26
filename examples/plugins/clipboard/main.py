import json
import os
import select
import sys
import time
from collections import OrderedDict


class Clipboard:
    def __init__(self, config, send, clock=time.monotonic):
        self.config = config
        self.send = send
        self.clock = clock
        self.entries = OrderedDict()
        self.collecting = config['collect']
        self.revision = 0
        self.request_id = 0
        self.pending = {}
        self.error = None
        self.copy_error = None
        # The entry now on the clipboard; None after a copy the history leaves out.
        self.current = None
        self.request('clipboard.subscribe', enabled=self.collecting)
        self.snapshot()

    def request(self, operation, **fields):
        self.request_id += 1
        self.send({'type': 'request', 'id': self.request_id,
                   'request': {'operation': operation, **fields}})
        return self.request_id

    def release(self, handles):
        for offset in range(0, len(handles), 128):
            self.request('blobs.release', blobs=handles[offset:offset + 128])

    def expiry_timeout(self):
        if not self.entries:
            return None
        oldest = min(item['at'] for item in self.entries.values())
        return max(0, oldest + self.config['retention_minutes'] * 60 - self.clock())

    def trim(self):
        now = self.clock()
        removed = [key for key, item in self.entries.items()
                   if now - item['at'] >= self.config['retention_minutes'] * 60]
        for key in removed:
            del self.entries[key]
        limit = self.config['max_mb'] * 1024 * 1024
        used = sum(item['bytes'] for item in self.entries.values())
        while self.entries and (len(self.entries) > 128 or used > limit):
            key, item = self.entries.popitem(last=True)
            removed.append(key)
            used -= item['bytes']
        self.release(removed)
        return bool(removed)

    def snapshot(self):
        self.revision += 1
        def action(key, label, icon, enabled=True):
            return {'type': 'icon_action', 'key': key, 'id': key, 'label': label,
                    'icon': icon, 'enabled': enabled}

        ordered = sorted(self.entries.items(), key=lambda pair: not pair[1]['pinned'])
        nodes = []
        if self.error or self.copy_error:
            nodes.append({'type': 'text', 'key': 'error', 'text': (self.error or self.copy_error)[:512], 'tone': 'danger'})
        for key, item in ordered:
            nodes.append({'type': 'entry', 'key': key, 'label': self.label(item, 96),
                          'thumbnail': key,
                          'copy': key, 'delete': 'delete/' + key, 'pin': 'pin/' + key,
                          'pinned': item['pinned']})
        if not self.entries:
            nodes.append({'type': 'text', 'key': 'empty',
                          'text': ('Copy text, an image or files to begin.' if self.collecting else
                                   'Nothing is collected while paused.'), 'tone': 'muted'})
        footer = []
        if self.error or self.copy_error:
            footer.append(action('dismiss-error', 'Dismiss error', 'x'))
        footer.append({'type': 'toggle', 'key': 'collect', 'id': 'collect',
                       'label': 'Save history', 'hide_label': True, 'value': self.collecting})
        header = [action('clear', 'Clear history', 'trash-2', bool(self.entries))]
        height = max(180, 128 + max(1, min(8, len(ordered))) * 40 +
                     (64 if self.error or self.copy_error else 0))
        element = {
            'id': 'history', 'icon': 'clipboard', 'label': 'Clipboard',
            'tooltip': f"Clipboard history · {len(self.entries)} items" +
                       ('' if self.collecting else ' · paused'),
            'panel': {'title': 'Clipboard history', 'width': 400, 'height': height,
                      'nodes': nodes, 'header': header, 'footer': footer, 'entry_list': True},
        }
        # The entry on the clipboard; the Shell hides it while the screen is captured or shared.
        if self.config.get('show_preview', True) and self.collecting and self.current in self.entries:
            element['preview'] = {'text': self.label(self.entries[self.current], 120),
                                  'item': self.current}
        self.send({'type': 'snapshot', 'revision': self.revision, 'elements': [element]})

    @staticmethod
    def label(item, limit):
        """The entry's preview on one line with whitespace collapsed, at most `limit` UTF-8 bytes."""
        text = ' '.join(item['preview'].split())
        return text.encode('utf-8')[:limit].decode('utf-8', errors='ignore') or '(Whitespace)'

    def handle(self, message):
        changed = self.trim()
        kind = message['type']
        if kind == 'ping':
            self.send({'type': 'pong', 'sequence': message['sequence']})
        elif kind == 'config':
            collect_changed = message['config']['collect'] != self.config['collect']
            self.config = message['config']
            if collect_changed:
                self.collecting = self.config['collect']
            self.request('clipboard.subscribe', enabled=self.collecting)
            self.trim()
            changed = True
        elif kind == 'provider':
            data = message['data']
            if data.get('provider') != 'clipboard':
                return
            event = data['event']
            if event == 'entry' and self.collecting:
                key = data['blob']
                if not data['fresh'] and key not in self.entries:
                    self.release([key])
                    if changed:
                        self.snapshot()
                    return
                self.copy_error = None
                old = self.entries.get(key)
                self.entries[key] = {**data, 'at': old['at'] if old else self.clock(),
                                     'pinned': old['pinned'] if old else False}
                self.entries.move_to_end(key, last=False)
                self.current = key
                self.trim()
            elif event == 'withheld':
                self.current = None
            elif event == 'entry':
                if data['blob'] not in self.entries:
                    self.release([data['blob']])
            elif event == 'removed':
                for key in data['blobs']:
                    self.entries.pop(key, None)
            elif event == 'unavailable':
                self.entries.clear()
                self.pending.clear()
                self.error = data['message']
            elif event == 'error':
                self.current = None
                self.copy_error = data['message']
            changed = True
        elif kind == 'action':
            action = message['action']
            if action == 'clear':
                self.release(list(self.entries))
                self.entries.clear()
                self.pending.clear()
            elif action == 'dismiss-error':
                self.error = None
                self.copy_error = None
            elif action == 'collect':
                self.collecting = bool(message['value'])
                self.request('clipboard.subscribe', enabled=self.collecting)
            elif action.startswith('delete/') and action[7:] in self.entries:
                key = action[7:]
                del self.entries[key]
                self.release([key])
                self.pending = {request: entry for request, entry in self.pending.items() if entry != key}
            elif action.startswith('pin/') and action[4:] in self.entries:
                self.entries[action[4:]]['pinned'] = bool(message['value'])
            elif action in self.entries:
                if len(self.pending) < 8:
                    request = self.request('clipboard.restore', blob=action,
                                           gesture=message['gesture'])
                    self.pending[request] = action
                else:
                    self.error = 'Clipboard is busy. Try copying again.'
            changed = True
        elif kind == 'response':
            key = self.pending.pop(message['id'], None)
            if key is not None:
                if message['result']['ok'] and key in self.entries:
                    self.copy_error = None
                    self.entries.move_to_end(key, last=False)
                    self.current = key
                elif not message['result']['ok']:
                    self.error = message['result']['error'] or 'Entry is no longer available.'
                changed = True
            elif not message['result']['ok']:
                self.error = message['result']['error']
                changed = True
        if changed:
            self.snapshot()


def main():
    def send(value):
        print(json.dumps(value, separators=(',', ':'), ensure_ascii=False), flush=True)
    send({'type': 'hello', 'protocol': 1, 'plugin': 'clipboard'})
    source = sys.stdin.fileno()
    pending = b''
    clipboard = None
    while True:
        timeout = clipboard.expiry_timeout() if clipboard is not None else None
        if not select.select([source], [], [], timeout)[0]:
            if clipboard.trim():
                clipboard.snapshot()
            continue
        chunk = os.read(source, 65536)
        if not chunk:
            return
        *frames, pending = (pending + chunk).split(b'\n')
        for frame in frames:
            message = json.loads(frame)
            if clipboard is None:
                clipboard = Clipboard(message['config'], send)
            else:
                clipboard.handle(message)


if __name__ == '__main__':
    main()
