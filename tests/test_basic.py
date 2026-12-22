"""
Basic tests for the application to verify the testing framework works.
"""

import pytest


@pytest.mark.unit
def test_app_exists(app):
    """Test that the app exists and is configured."""
    assert app is not None
    assert app.config["TESTING"] is True


@pytest.mark.unit
def test_api_server_time(client):
    """Test that the unauthenticated server-time endpoint responds."""
    response = client.get("/_api/server-time")
    assert response.status_code == 200


@pytest.mark.unit
def test_api_server_time_is_readable_from_any_site(client):
    """Pages served elsewhere, such as a camera's own page, read the server's clock."""
    response = client.get("/_api/server-time", headers={"Origin": "http://192.168.73.1"})
    assert response.status_code == 200
    assert response.headers["Access-Control-Allow-Origin"] == "*"
    assert "Access-Control-Allow-Credentials" not in response.headers
