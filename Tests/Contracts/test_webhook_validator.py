#!/usr/bin/env python3
"""Independent synthetic controls for the webhook wire validator."""
import copy
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location('validator', Path(__file__).with_name('validate_server_webhook_http.py'))
validator = importlib.util.module_from_spec(spec)
spec.loader.exec_module(validator)


def fixture():
    doc = {'paths': {}}
    rows = []
    for provider, operation in [('github', 'receiveHostedGithubWebhook'), ('linear', 'receiveHostedLinearWebhook')]:
        doc['paths'][f'/webhooks/{provider}/{{subscriptionId}}'] = {'post': {'operationId': operation, 'responses': {status: {'description': 'bodyless'} for status in validator.EXPECTED}}}
        for status in [200, 200, 400, 400, 400, 400, 400, 403, 404, 409, 413, 503]:
            rows.append({'provider': provider, 'method': 'POST', 'path': f'/webhooks/{provider}/subscription', 'case': 'synthetic', 'status': status, 'responseHeaders': [['content-length', '0']], 'responseBodyHex': ''})
    rows.append({'provider': 'unknown', 'method': 'POST', 'path': '/webhooks/unknown/synthetic-subscription', 'case': 'unknown_provider', 'status': 404, 'responseHeaders': [['content-length', '0']], 'responseBodyHex': ''})
    return doc, rows


class WebhookControls(unittest.TestCase):
    def setUp(self):
        self.doc, self.rows = fixture()

    def test_positive_coverage(self):
        validator.validate(self.doc, self.rows)

    def reject(self, mutate):
        doc, rows = copy.deepcopy(self.doc), copy.deepcopy(self.rows)
        mutate(doc, rows)
        with self.assertRaises((ValueError, KeyError)):
            validator.validate(doc, rows)

    def test_wrong_provider(self):
        self.reject(lambda d, r: r[0].update(provider='linear'))

    def test_wrong_path(self):
        self.reject(lambda d, r: r[0].update(path='/webhooks/github/../../linear'))

    def test_undocumented_status(self):
        self.reject(lambda d, r: r[0].update(status=418))

    def test_nonempty_body(self):
        self.reject(lambda d, r: r[0].update(responseBodyHex='7b7d'))

    def test_missing_required_status(self):
        self.reject(lambda d, r: r[11].update(status=200))

    def test_sensitive_header_and_unknown_data(self):
        self.reject(lambda d, r: r[0]['responseHeaders'].append(['set-cookie', 'synthetic']))
        self.reject(lambda d, r: r[0].update(requestBody='synthetic'))

    def test_oas_drift(self):
        self.reject(lambda d, r: d['paths']['/webhooks/github/{subscriptionId}']['post']['responses'].pop('503'))


if __name__ == '__main__':
    unittest.main()
