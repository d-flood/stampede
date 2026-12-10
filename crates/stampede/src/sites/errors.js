if (parent !== window) addEventListener('error', (event) => parent.postMessage({ type: 'stampede-script-error', message: event.message }, '*'));
