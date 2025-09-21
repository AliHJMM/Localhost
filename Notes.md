- bind Listener and set non-blocking
- We do Non-blocking because we are creating a single-threaded server so we cant just wait for connections to connect
- We need a way to do other things while listening for connections
- We dont want server to Freeze while waiting for connections

- accept connections, if nothing pending, we back off
- accept()

- epoll: we tell OS to watch the sockets and tell us if something changed (we set it to read or write later)
- Single Thread, we make kernel terminal watch the sockets, it returns a list of 5 sockets that are changed

- Without epoll lets say we have 100 client, we loop through them all and try to read from them
- lets say only 5 has data, by this we wasted time looping through 95 clients
- so epoll helps us to avoid this by notifying us only when something changes

- fd is an integer that represents resources saved in kernel
- we use fd rather than knowing everything about the resource
