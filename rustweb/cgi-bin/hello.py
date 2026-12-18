import os

print("Content-Type: text/plain")
print()
print("Hello from CGI!")
print("Method:", os.environ.get("REQUEST_METHOD"))
print("Query:", os.environ.get("QUERY_STRING"))
