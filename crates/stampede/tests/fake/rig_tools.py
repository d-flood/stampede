import json
import subprocess
from pathlib import Path


def call(config, name, arguments, timeout=30):
    request = {'id': 1, 'method': 'tools/call', 'params': {'name': name, 'arguments': arguments}}
    result = subprocess.run([config['command'], *config['args']], input=json.dumps(request) + '\n', capture_output=True, text=True, timeout=timeout)
    if result.returncode:
        raise RuntimeError(result.stderr)
    return json.loads(result.stdout)['result']


def delegate(config, arguments):
    rigs = call(config, 'list_rigs', {})
    if arguments['rig'] not in [rig['name'] for rig in json.loads(rigs['content'][0]['text'])]:
        raise RuntimeError(f'rig was not discoverable: {rigs}')
    launch = call(config, 'delegate_to_rig', arguments)
    result = call(config, 'wait_for_subagent', {'subagent': launch['structuredContent']['id']})
    Path('delegation-result.json').write_text(json.dumps(result))
    if result.get('isError') or result['structuredContent']['outcome'] != 'completed':
        raise RuntimeError(f'delegation failed: {result}')
    if 'incorrect value' not in result['structuredContent']['report']:
        raise RuntimeError(f'review finding was not returned: {result}')
    Path('reviewed.txt').write_bytes(b'corrected value\n')
    return launch


def ask(config, arguments):
    arguments = json.loads(json.dumps(arguments).replace('/tmp/stampede-chat', json.dumps(str(Path.cwd()))[1:-1]))
    result = call(config, 'ask_questions', arguments, timeout=120)
    pending = Path('questions-result.tmp')
    pending.write_text(json.dumps(result))
    pending.replace('questions-result.json')
    return result
